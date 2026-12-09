//! Safe libaom `AomCodecCtx` RAII wrapper and control configuration.

use super::color::{MATRIX, PRIMARIES, RANGE, TRANSFER};
use super::config::{
    Shape, Stream, COST_UPDATES, INTRA_BLOCK_COPY, PALETTE, QUANTISER, REFERENCE_MOTION_VECTORS,
    SPEED, SUPERBLOCK_SIZE,
};
use super::encoder::{Failed, Planes};
use super::ffi;
use crate::protocol::Coding;
use std::ffi::c_int;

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

    pub(crate) fn open(stream: &Stream) -> Result<Context, Failed> {
        let shape = stream.shape;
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
            cfg.g_threads = stream.threads;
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
            e.control(
                "primaries",
                ffi::AV1E_SET_COLOR_PRIMARIES,
                PRIMARIES as c_int,
            )?;
            e.control(
                "transfer",
                ffi::AV1E_SET_TRANSFER_CHARACTERISTICS,
                TRANSFER as c_int,
            )?;
            e.control("matrix", ffi::AV1E_SET_MATRIX_COEFFICIENTS, MATRIX as c_int)?;
            e.control("range", ffi::AV1E_SET_COLOR_RANGE, RANGE as c_int)?;
            e.control(
                "superblock",
                ffi::AV1E_SET_SUPERBLOCK_SIZE,
                SUPERBLOCK_SIZE as c_int,
            )?;
            e.control("row threads", ffi::AV1E_SET_ROW_MT, 1)?;
            e.control(
                "tile columns",
                ffi::AV1E_SET_TILE_COLUMNS,
                stream.log2_tiles as c_int,
            )?;
            Ok(e)
        }
    }

    pub(crate) fn encode(
        &mut self,
        (shape, frame): (Shape, i64),
        p: &Planes<'_>,
        coding: Coding,
        out: &mut Vec<u8>,
    ) -> Result<Coding, Failed> {
        let flags = match coding {
            Coding::Key => ffi::AOM_EFLAG_FORCE_KF as ffi::AomEncFrameFlags,
            Coding::Delta => 0,
        };
        let mut got = Out::Nothing;
        // SAFETY: `img` points into `p`'s planes only during `aom_codec_encode`.
        unsafe {
            let mut img: ffi::AomImage = std::mem::zeroed();
            ffi::aom_img_wrap(
                &mut img,
                ffi::AOM_IMG_FMT_I420,
                shape.width,
                shape.height,
                1,
                p.y.as_ptr() as *mut u8,
            );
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
                    out.extend_from_slice(std::slice::from_raw_parts(f.buf as *const u8, f.sz));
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
            Out::One(one) if one == coding => Ok(one),
            Out::One(_) => Err(broken("a frame coded as asked")),
            Out::More => Err(broken("one frame for the picture")),
        }
    }

    pub(crate) fn sequence_header(&mut self) -> Result<Vec<u8>, Failed> {
        // SAFETY: live context; libaom allocates `headers` and `headers->buf` via malloc.
        unsafe {
            let headers = ffi::aom_codec_get_global_headers(&mut self.0);
            if headers.is_null() {
                return Err(broken("the sequence header"));
            }
            let h = &*headers;
            let header = std::slice::from_raw_parts(h.buf as *const u8, h.sz).to_vec();
            libc::free(h.buf);
            libc::free(headers.cast());
            Ok(header)
        }
    }
}
