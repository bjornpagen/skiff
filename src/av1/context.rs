//! Safe libaom `AomCodecCtx` RAII wrapper and control configuration.

use super::color::cicp;
use super::config::{
    Shape, Stream, CDF_UPDATE_MODE, COST_UPDATES, ENABLE_CDEF, INTRA_BLOCK_COPY,
    LOOPFILTER_CONTROL, PALETTE, QUANTISER, REFERENCE_MOTION_VECTORS, SPEED, SUPERBLOCK_SIZE,
};
use super::encoder::{Failed, FrameCoding, Planes};
use super::ffi;
use crate::protocol::Coding;
use std::ffi::c_int;

/// 16x16 macroblock grid granularity expected by libaom's `aom_active_map_t`.
///
/// @limitKind published
/// @owner libaom (`aom/aomcx.h`, `struct aom_active_map`)
/// @unit pixels
/// @scope side length of each active-map cell passed to `AOME_SET_ACTIVEMAP`
/// @constraint protocol constant
/// @source https://aomedia.googlesource.com/aom/+/refs/tags/v3.13.1/aom/aomcx.h
/// @quote specify an on (1) or off (0) each 16x16 region within a frame
/// @verified 2026-12-09
pub const ACTIVE_MAP_BLOCK: u32 = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Out {
    Nothing,
    One(Coding),
    More,
}

fn ok(what: &'static str, error: ffi::AomCodecErr) -> Result<(), Failed> {
    match error {
        ffi::AOM_CODEC_OK => Ok(()),
        error => Err(Failed::new(what, error)),
    }
}

fn broken(what: &'static str) -> Failed {
    Failed::new(what, ffi::AOM_CODEC_ERROR)
}

/// Initialised libaom codec context, destroyed on drop.
pub(crate) struct Context(ffi::AomCodecCtx);

// SAFETY: owned and used by one thread at a time.
unsafe impl Send for Context {}

impl Drop for Context {
    fn drop(&mut self) {
        // SAFETY: initialised and destroyed once.
        unsafe { ffi::aom_codec_destroy(&mut self.0) };
    }
}

impl Context {
    fn control(
        &mut self,
        what: &'static str,
        id: ffi::AomeEncControlId,
        value: c_int,
    ) -> Result<(), Failed> {
        // SAFETY: integer control on live context.
        ok(what, unsafe {
            ffi::aom_codec_control(&mut self.0, id as c_int, value)
        })
    }

    fn set_active_map(&mut self, map: &mut ffi::AomActiveMap) -> Result<(), Failed> {
        // SAFETY: `AOME_SET_ACTIVEMAP` copies from `aom_active_map_t *` synchronously.
        ok("active map", unsafe {
            ffi::aom_codec_control(
                &mut self.0,
                ffi::AOME_SET_ACTIVEMAP as c_int,
                map as *mut ffi::AomActiveMap,
            )
        })
    }

    pub(crate) fn open(stream: &Stream) -> Result<Context, Failed> {
        let shape = stream.shape;
        let color = cicp();
        // SAFETY: C calls on stack structs owned by this function, every result checked.
        unsafe {
            let iface = ffi::aom_codec_av1_cx();
            let mut cfg: ffi::AomCodecEncCfg = std::mem::zeroed();
            ok(
                "default config",
                ffi::aom_codec_enc_config_default(iface, &mut cfg, ffi::AOM_USAGE_REALTIME),
            )?;
            cfg.g_w = shape.width;
            cfg.g_h = shape.height;
            cfg.g_timebase = ffi::AomRational {
                num: 1,
                den: crate::video::FRAMERATE as c_int,
            };
            cfg.g_threads = stream.tiling.threads;
            cfg.g_lag_in_frames = 0;
            cfg.rc_dropframe_thresh = 0;
            cfg.rc_min_quantizer = QUANTISER;
            cfg.rc_max_quantizer = QUANTISER;
            cfg.kf_mode = ffi::AOM_KF_DISABLED;
            let mut ctx: ffi::AomCodecCtx = std::mem::zeroed();
            ok(
                "init",
                ffi::aom_codec_enc_init_ver(
                    &mut ctx,
                    iface,
                    &cfg,
                    0,
                    ffi::AOM_ENCODER_ABI_VERSION as c_int,
                ),
            )?;
            let mut e = Context(ctx);
            e.control("speed", ffi::AOME_SET_CPUUSED, SPEED)?;
            e.control(
                "screen content",
                ffi::AV1E_SET_TUNE_CONTENT,
                ffi::AOM_CONTENT_SCREEN as c_int,
            )?;
            e.control("palette", ffi::AV1E_SET_ENABLE_PALETTE, PALETTE)?;
            e.control(
                "intra block copy",
                ffi::AV1E_SET_ENABLE_INTRABC,
                INTRA_BLOCK_COPY,
            )?;
            e.control(
                "coefficient cost updates",
                ffi::AV1E_SET_COEFF_COST_UPD_FREQ,
                COST_UPDATES,
            )?;
            e.control(
                "mode cost updates",
                ffi::AV1E_SET_MODE_COST_UPD_FREQ,
                COST_UPDATES,
            )?;
            e.control(
                "motion vector cost updates",
                ffi::AV1E_SET_MV_COST_UPD_FREQ,
                COST_UPDATES,
            )?;
            e.control(
                "block copy vector cost updates",
                ffi::AV1E_SET_DV_COST_UPD_FREQ,
                COST_UPDATES,
            )?;
            e.control(
                "reference motion vectors",
                ffi::AV1E_SET_ENABLE_REF_FRAME_MVS,
                REFERENCE_MOTION_VECTORS,
            )?;
            e.control("cdef", ffi::AV1E_SET_ENABLE_CDEF, ENABLE_CDEF)?;
            e.control(
                "loop filter",
                ffi::AV1E_SET_LOOPFILTER_CONTROL,
                LOOPFILTER_CONTROL,
            )?;
            e.control(
                "cdf update mode",
                ffi::AV1E_SET_CDF_UPDATE_MODE,
                CDF_UPDATE_MODE,
            )?;
            e.control(
                "primaries",
                ffi::AV1E_SET_COLOR_PRIMARIES,
                color.primaries as c_int,
            )?;
            e.control(
                "transfer",
                ffi::AV1E_SET_TRANSFER_CHARACTERISTICS,
                color.transfer as c_int,
            )?;
            e.control(
                "matrix",
                ffi::AV1E_SET_MATRIX_COEFFICIENTS,
                color.matrix as c_int,
            )?;
            e.control("range", ffi::AV1E_SET_COLOR_RANGE, color.range as c_int)?;
            e.control(
                "superblock",
                ffi::AV1E_SET_SUPERBLOCK_SIZE,
                SUPERBLOCK_SIZE as c_int,
            )?;
            e.control(
                "row threads",
                ffi::AV1E_SET_ROW_MT,
                c_int::from(stream.tiling.row_mt),
            )?;
            // Do NOT set AV1E_SET_TARGET_SEQ_LEVEL_IDX here: enabling an explicit target level
            // activates libaom's HRD decoder_model_process_frame() checker, which hits assert(0)
            // in av1/encoder/level.c when constant-quantiser realtime bursts exceed a level's
            // Main-tier MaxBitrate. Leaving seq_level_idx at libaom's default (31 / max params)
            // avoids the HRD abort while Stream::codec() continues advertising the Annex A level.
            e.control(
                "tile columns",
                ffi::AV1E_SET_TILE_COLUMNS,
                stream.tiling.log2_cols as c_int,
            )?;
            e.control(
                "tile rows",
                ffi::AV1E_SET_TILE_ROWS,
                stream.tiling.log2_rows as c_int,
            )?;
            Ok(e)
        }
    }

    pub(crate) fn encode(
        &mut self,
        (shape, frame): (Shape, i64),
        p: &Planes<'_>,
        coding: FrameCoding<'_>,
        out: &mut Vec<u8>,
    ) -> Result<Coding, Failed> {
        validate_planes(shape, p)?;
        let mb_rows = shape.height.div_ceil(ACTIVE_MAP_BLOCK);
        let mb_cols = shape.width.div_ceil(ACTIVE_MAP_BLOCK);
        let (expected, flags, mut active_map) = match coding {
            FrameCoding::Key => (
                Coding::Key,
                ffi::AOM_EFLAG_FORCE_KF as ffi::AomEncFrameFlags,
                ffi::AomActiveMap {
                    active_map: std::ptr::null_mut(),
                    rows: mb_rows,
                    cols: mb_cols,
                },
            ),
            FrameCoding::DeltaFull => (
                Coding::Delta,
                0,
                ffi::AomActiveMap {
                    active_map: std::ptr::null_mut(),
                    rows: mb_rows,
                    cols: mb_cols,
                },
            ),
            FrameCoding::DeltaActive(map) => {
                if map.rows != mb_rows
                    || map.cols != mb_cols
                    || map.cells.len() != (mb_rows as usize) * (mb_cols as usize)
                {
                    return Err(broken("active map dimensions match stream shape"));
                }
                (
                    Coding::Delta,
                    0,
                    ffi::AomActiveMap {
                        active_map: map.cells.as_ptr() as *mut u8,
                        rows: map.rows,
                        cols: map.cols,
                    },
                )
            }
        };
        // Set or clear libaom's active map explicitly on every frame so stale map state
        // from a partial delta can never carry over into a keyframe or full-frame delta.
        self.set_active_map(&mut active_map)?;

        let mut got = Out::Nothing;
        // SAFETY: `p`'s strides and slice lengths were validated above; `img` borrows `p`
        // strictly for the duration of `aom_codec_encode`.
        unsafe {
            let mut img: ffi::AomImage = std::mem::zeroed();
            let wrapped = ffi::aom_img_wrap(
                &mut img,
                ffi::AOM_IMG_FMT_I420,
                shape.width,
                shape.height,
                1,
                p.y.as_ptr() as *mut u8,
            );
            if wrapped.is_null() {
                return Err(broken("aom_img_wrap"));
            }
            img.planes[0] = p.y.as_ptr() as *mut u8;
            img.planes[1] = p.u.as_ptr() as *mut u8;
            img.planes[2] = p.v.as_ptr() as *mut u8;
            img.stride[0] = p.stride_y as c_int;
            img.stride[1] = p.stride_uv as c_int;
            img.stride[2] = p.stride_uv as c_int;
            ok(
                "encode",
                ffi::aom_codec_encode(&mut self.0, &img, frame, 1, flags),
            )?;
            let mut iter: ffi::AomCodecIter = std::ptr::null();
            loop {
                let pkt = ffi::aom_codec_get_cx_data(&mut self.0, &mut iter);
                if pkt.is_null() {
                    break;
                }
                if (*pkt).kind == ffi::AOM_CODEC_CX_FRAME_PKT {
                    let f = &(*pkt).data.frame;
                    if f.sz > 0 {
                        if f.buf.is_null() {
                            return Err(broken("non-null frame buffer"));
                        }
                        out.extend_from_slice(std::slice::from_raw_parts(f.buf as *const u8, f.sz));
                    }
                    let is = match f.flags & ffi::AOM_FRAME_IS_KEY {
                        0 => Coding::Delta,
                        _ => Coding::Key,
                    };
                    got = match got {
                        Out::Nothing => Out::One(is),
                        Out::One(_) | Out::More => Out::More,
                    };
                }
            }
        }
        match got {
            Out::Nothing => Err(broken("a frame for the picture")),
            Out::One(one) if one == expected => Ok(one),
            Out::One(_) => Err(broken("a frame coded as asked")),
            Out::More => Err(broken("one frame for the picture")),
        }
    }

    #[cfg(test)]
    pub(crate) fn sequence_header(&mut self) -> Result<Vec<u8>, Failed> {
        // SAFETY: live context; libaom allocates `headers` and `headers->buf` via malloc.
        unsafe {
            let headers = ffi::aom_codec_get_global_headers(&mut self.0);
            if headers.is_null() {
                return Err(broken("the sequence header"));
            }
            let h = &*headers;
            let result = if h.sz == 0 {
                Ok(Vec::new())
            } else if h.buf.is_null() {
                Err(broken("non-null sequence header buffer"))
            } else {
                Ok(std::slice::from_raw_parts(h.buf as *const u8, h.sz).to_vec())
            };
            if !h.buf.is_null() {
                libc::free(h.buf);
            }
            libc::free(headers.cast());
            result
        }
    }
}

fn validate_planes(shape: Shape, p: &Planes<'_>) -> Result<(), Failed> {
    let w = shape.width as usize;
    let h = shape.height as usize;
    if w == 0 || h == 0 {
        return Err(broken("non-zero picture dimensions"));
    }
    let cw = w.div_ceil(2);
    let ch = h.div_ceil(2);
    if p.stride_y < w
        || p.stride_uv < cw
        || c_int::try_from(p.stride_y).is_err()
        || c_int::try_from(p.stride_uv).is_err()
    {
        return Err(broken("valid I420 strides"));
    }
    let y_need = (h - 1)
        .checked_mul(p.stride_y)
        .and_then(|o| o.checked_add(w))
        .ok_or_else(|| broken("luma plane bounds"))?;
    let uv_need = (ch - 1)
        .checked_mul(p.stride_uv)
        .and_then(|o| o.checked_add(cw))
        .ok_or_else(|| broken("chroma plane bounds"))?;
    if p.y.len() < y_need || p.u.len() < uv_need || p.v.len() < uv_need {
        return Err(broken("I420 plane slice lengths match shape and stride"));
    }
    Ok(())
}
