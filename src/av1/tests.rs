//! Tests for AV1 level selection, 2D tiling, codec strings, temporal unit delimiting,
//! full-range CICP signaling, and real libaom encode/decode ActiveMap round-trips.

use super::config::{Row, LEVELS, MAX_ENCODE_THREADS};
use super::{
    undelimited, Encoder, FrameCoding, Level, Planes, Shape, Stream, Undelimited, Unleveled,
    TEMPORAL_DELIMITER,
};
use crate::convert::I420;
use crate::protocol::Coding;
use crate::video::damage::ActiveMap;
use crate::xorshift::Xorshift;
use std::collections::BTreeSet;
use std::num::NonZeroUsize;

mod dec_ffi {
    include!(concat!(env!("OUT_DIR"), "/aom_dec.rs"));

    use super::super::ffi::{
        AomCodecCtx, AomCodecErr, AomCodecFlags, AomCodecIface, AomCodecIter, AomImage,
    };
    use std::ffi::{c_int, c_void};

    extern "C" {
        pub fn aom_codec_av1_dx() -> *mut AomCodecIface;
        pub fn aom_codec_dec_init_ver(
            ctx: *mut AomCodecCtx,
            iface: *mut AomCodecIface,
            cfg: *const c_void,
            flags: AomCodecFlags,
            ver: c_int,
        ) -> AomCodecErr;
        pub fn aom_codec_decode(
            ctx: *mut AomCodecCtx,
            data: *const u8,
            data_sz: usize,
            user_priv: *mut c_void,
        ) -> AomCodecErr;
        pub fn aom_codec_get_frame(ctx: *mut AomCodecCtx, iter: *mut AomCodecIter)
            -> *mut AomImage;
    }
}

fn within(shape: Shape, row: &Row) -> bool {
    let samples = u64::from(shape.width) * u64::from(shape.height);
    samples <= row.picture
        && shape.width <= row.width
        && shape.height <= row.height
        && samples * u64::from(crate::video::FRAMERATE) <= row.display_rate
}

fn shapes_at_the_bounds(rng: &mut Xorshift) -> Vec<Shape> {
    let rate = u64::from(crate::video::FRAMERATE);
    let mut shapes = Vec::new();
    for row in &LEVELS {
        for samples in [row.picture, row.display_rate / rate] {
            let width = 2 * rng.range(160, 4096) as u32;
            let height = (samples / u64::from(width)) as u32 & !1;
            if height >= 2 {
                shapes.extend([0, 2].map(|more| Shape {
                    width,
                    height: height + more,
                }));
            }
        }
        let side = 2 * rng.range(8, 240) as u32;
        shapes.extend([0, 2].map(|more| Shape {
            width: row.width + more,
            height: side,
        }));
        shapes.extend([0, 2].map(|more| Shape {
            width: side,
            height: row.height + more,
        }));
    }
    shapes
}

#[test]
fn a_stream_is_the_lowest_level_and_balanced_2d_tiling() {
    let cores_64 = NonZeroUsize::new(64).unwrap();
    let cores_16 = NonZeroUsize::new(16).unwrap();
    let cores_8 = NonZeroUsize::new(8).unwrap();

    // Level 6.3 (19) is present as the highest Annex A level entry.
    assert_eq!(LEVELS.last().unwrap().level, Level(19));

    // Portrait iPad Pro 13" M5 @ 120 fps -> Level 5.2 (14), 4x8 = 32 tiles / 16 threads, row_mt=false.
    let ipad_portrait = Stream::new(
        Shape {
            width: 2064,
            height: 2752,
        },
        cores_64,
    )
    .unwrap();
    assert_eq!(ipad_portrait.codec(), "av01.0.14M.08");
    assert_eq!(ipad_portrait.protocol_codec().as_str(), "av01.0.14M.08");
    assert_eq!(
        (
            ipad_portrait.tiling.cols(),
            ipad_portrait.tiling.rows(),
            ipad_portrait.tiling.threads,
            ipad_portrait.tiling.row_mt
        ),
        (4, 8, 16, false)
    );

    // Landscape MacBook Pro @ 120 fps -> Level 5.2 (14), 8x4 = 32 tiles / 16 threads, row_mt=false.
    let mbp = Stream::new(
        Shape {
            width: 3024,
            height: 1898,
        },
        cores_64,
    )
    .unwrap();
    assert_eq!(mbp.codec(), "av01.0.14M.08");
    assert_eq!(
        (
            mbp.tiling.cols(),
            mbp.tiling.rows(),
            mbp.tiling.threads,
            mbp.tiling.row_mt
        ),
        (8, 4, 16, false)
    );

    // Same landscape size on 8 cores -> 4x4 = 16 tiles / 8 threads (2 tiles/thread!), row_mt=false.
    let mbp_8 = Stream::new(
        Shape {
            width: 3024,
            height: 1898,
        },
        cores_8,
    )
    .unwrap();
    assert_eq!(
        (
            mbp_8.tiling.cols(),
            mbp_8.tiling.rows(),
            mbp_8.tiling.threads,
            mbp_8.tiling.row_mt
        ),
        (4, 4, 8, false)
    );

    // 16-core host at 2064x2070 gets 4x8 = 32 tiles (2 tiles/thread) with row_mt=false.
    let ipad_16 = Stream::new(
        Shape {
            width: 2064,
            height: 2070,
        },
        cores_16,
    )
    .unwrap();
    assert_eq!(
        (
            ipad_16.tiling.cols(),
            ipad_16.tiling.rows(),
            ipad_16.tiling.threads,
            ipad_16.tiling.row_mt
        ),
        (4, 8, 16, false)
    );

    // 16-core host at 1920x1080 hits resolution tile cap (4x4 = 16 < 32), so row_mt=true.
    let fhd_16 = Stream::new(
        Shape {
            width: 1920,
            height: 1080,
        },
        cores_16,
    )
    .unwrap();
    assert_eq!(
        (
            fhd_16.tiling.cols(),
            fhd_16.tiling.rows(),
            fhd_16.tiling.threads,
            fhd_16.tiling.row_mt
        ),
        (4, 4, 16, true)
    );

    // Portrait iPad Pro 13" M5 + on-screen keyboard @ 120 fps -> Level 5.1 (13), 4x8 = 32 tiles / 16 threads.
    let ipad_keyboard = Stream::new(
        Shape {
            width: 2064,
            height: 2070,
        },
        cores_64,
    )
    .unwrap();
    assert_eq!(ipad_keyboard.codec(), "av01.0.13M.08");
    assert_eq!(
        (
            ipad_keyboard.tiling.cols(),
            ipad_keyboard.tiling.rows(),
            ipad_keyboard.tiling.threads
        ),
        (4, 8, 16)
    );

    // Xvfb 3840x3840 max framebuffer @ 120 fps -> Level 6.1 (17), 8x4 = 32 tiles / 16 threads.
    let xvfb_max = Stream::new(
        Shape {
            width: 3840,
            height: 3840,
        },
        cores_64,
    )
    .unwrap();
    assert_eq!(xvfb_max.codec(), "av01.0.17M.08");
    assert_eq!(
        (
            xvfb_max.tiling.cols(),
            xvfb_max.tiling.rows(),
            xvfb_max.tiling.threads
        ),
        (8, 4, 16)
    );

    // Known Annex A level assignments at 120 fps.
    for ((width, height), level) in [
        ((1920, 1080), 12), // 5.0
        ((2064, 2752), 14), // 5.2
        ((3024, 1898), 14), // 5.2
        ((3840, 2160), 14), // 5.2
        ((3840, 3840), 17), // 6.1
        ((6000, 4000), 18), // 6.2
    ] {
        let example = Stream::new(Shape { width, height }, NonZeroUsize::MIN).unwrap();
        assert_eq!(example.level, Level(level), "{width}x{height}");
    }

    // Randomized boundary sweep: every row in LEVELS is uniquely reachable, tiling always
    // obeys Annex A MaxTileCols, MaxTiles, MAX_TILE_WIDTH, and core budget.
    let mut rng = Xorshift::new(0x3c6e_f372_fe94_f82b);
    let (mut levels, mut refused) = (BTreeSet::new(), 0);
    for _ in 0..50 {
        for shape in shapes_at_the_bounds(&mut rng) {
            let cores = NonZeroUsize::new(rng.range(1, 65) as usize).unwrap();
            let lowest = LEVELS.iter().find(|r| within(shape, r));
            let row = match (Stream::new(shape, cores), lowest) {
                (Ok(stream), Some(row)) => {
                    assert_eq!(stream.level, row.level, "{shape:?}");
                    assert_eq!(stream.codec(), format!("av01.0.{:02}M.08", row.level.0));
                    assert_eq!(stream.protocol_codec().as_str(), stream.codec());
                    let cols = stream.tiling.cols();
                    let rows = stream.tiling.rows();
                    let tiles = stream.tiling.tiles();
                    assert_eq!(cols * rows, tiles, "{shape:?}: cols*rows != tiles");
                    assert!(cols <= row.tile_columns, "{shape:?}: cols={cols}");
                    assert!(tiles <= row.max_tiles, "{shape:?}: tiles={tiles}");
                    assert!(
                        shape.width.div_ceil(cols) <= 4096,
                        "{shape:?}: tile width exceeds 4096"
                    );
                    assert_eq!(
                        stream.tiling.threads as usize,
                        (tiles as usize)
                            .min(cores.get())
                            .min(MAX_ENCODE_THREADS as usize)
                    );
                    assert_eq!(
                        stream.tiling.row_mt,
                        stream.tiling.threads > 1 && tiles < stream.tiling.threads * 2
                    );
                    row
                }
                (Err(Unleveled(s)), None) => {
                    assert_eq!(s, shape);
                    refused += 1;
                    continue;
                }
                (got, want) => panic!("{shape:?}: {got:?}, the lowest holding {want:?}"),
            };
            levels.insert(row.level);
        }
    }
    // Level 6.3 shares (picture, width, height, display_rate) with 6.2 (higher bitrate tier),
    // so every geometrically distinct level in LEVELS is reached.
    let distinct_geometric = LEVELS
        .iter()
        .map(|r| (r.picture, r.width, r.height, r.display_rate))
        .collect::<BTreeSet<_>>()
        .len();
    assert!(
        levels.len() == distinct_geometric && refused > 0,
        "reached {levels:?} ({}/{distinct_geometric}), {refused} refused",
        levels.len(),
    );
}

#[test]
fn stream_clamped_handles_oversized_xorg_and_multimonitor_bounds() {
    let cores = NonZeroUsize::new(16).unwrap();
    for shape in [
        Shape {
            width: 32_767,
            height: 32_767,
        },
        Shape {
            width: u32::MAX,
            height: u32::MAX,
        },
        Shape {
            width: 20_000,
            height: 100,
        },
        Shape {
            width: 100,
            height: 20_000,
        },
        Shape {
            width: 1920,
            height: 1080,
        },
    ] {
        let s = Stream::clamped(shape, cores);
        assert!(
            Stream::new(s.shape, cores).is_ok(),
            "clamped {shape:?} -> {:?} must be valid",
            s.shape
        );
        let _ = s.protocol_codec();
    }
    // In-range shapes are preserved untouched.
    let exact = Stream::clamped(
        Shape {
            width: 2064,
            height: 2752,
        },
        cores,
    );
    assert_eq!(
        exact.shape,
        Shape {
            width: 2064,
            height: 2752
        }
    );
}

#[test]
fn a_sample_is_its_unit_without_the_delimiter() {
    let mut rng = Xorshift::new(0x9216_d5d9_8979_fb1b);
    let mut refused = 0;
    for _ in 0..10_000 {
        let rest: Vec<u8> = (0..rng.below(40)).map(|_| rng.below(256) as u8).collect();
        let delimited = [&TEMPORAL_DELIMITER[..], &rest].concat();
        let got = undelimited(&bytes::Bytes::from(delimited)).unwrap();
        assert_eq!(got[..], rest[..]);
        let other = bytes::Bytes::from(rest.clone());
        match (undelimited(&other), rest.starts_with(&TEMPORAL_DELIMITER)) {
            (Ok(got), true) => assert_eq!(got[..], rest[2..]),
            (Err(Undelimited), false) => refused += 1,
            (Ok(_), false) | (Err(Undelimited), true) => panic!("{rest:02x?}"),
        }
    }
    assert!(refused > 9_000);
}

struct TestDecoder(super::ffi::AomCodecCtx);

impl Drop for TestDecoder {
    fn drop(&mut self) {
        unsafe { super::ffi::aom_codec_destroy(&mut self.0) };
    }
}

struct DecodedPicture {
    width: usize,
    height: usize,
    y: Vec<u8>,
    cp: super::ffi::AomColorPrimaries,
    tc: super::ffi::AomTransferCharacteristics,
    mc: super::ffi::AomMatrixCoefficients,
    range: super::ffi::AomColorRange,
}

impl TestDecoder {
    fn open() -> Self {
        unsafe {
            let mut ctx: super::ffi::AomCodecCtx = std::mem::zeroed();
            let err = dec_ffi::aom_codec_dec_init_ver(
                &mut ctx,
                dec_ffi::aom_codec_av1_dx(),
                std::ptr::null(),
                0,
                dec_ffi::AOM_DECODER_ABI_VERSION as std::ffi::c_int,
            );
            assert_eq!(err, super::ffi::AOM_CODEC_OK, "aom decoder init failed");
            Self(ctx)
        }
    }

    fn decode(&mut self, unit: &[u8]) -> DecodedPicture {
        unsafe {
            let err = dec_ffi::aom_codec_decode(
                &mut self.0,
                unit.as_ptr(),
                unit.len(),
                std::ptr::null_mut(),
            );
            assert_eq!(err, super::ffi::AOM_CODEC_OK, "aom decode failed: {err}");
            let mut iter: super::ffi::AomCodecIter = std::ptr::null();
            let img = dec_ffi::aom_codec_get_frame(&mut self.0, &mut iter);
            assert!(!img.is_null(), "decoder produced no picture");
            let img = &*img;
            let w = img.d_w as usize;
            let h = img.d_h as usize;
            let stride = img.stride[0] as usize;
            let mut y = Vec::with_capacity(w * h);
            for row in 0..h {
                let ptr = img.planes[0].add(row * stride);
                y.extend_from_slice(std::slice::from_raw_parts(ptr, w));
            }
            DecodedPicture {
                width: w,
                height: h,
                y,
                cp: img.cp,
                tc: img.tc,
                mc: img.mc,
                range: img.range,
            }
        }
    }
}

fn fill_rect(buf: &mut I420, x0: usize, y0: usize, x1: usize, y1: usize, val: u8) {
    let w = buf.width();
    let y_plane = buf.y_mut();
    for y in y0..y1 {
        for x in x0..x1 {
            y_plane[y * w + x] = val;
        }
    }
}

fn avg_rect(pic: &DecodedPicture, x0: usize, y0: usize, x1: usize, y1: usize) -> f64 {
    let mut sum = 0u64;
    let mut n = 0u64;
    for y in y0..y1 {
        for x in x0..x1 {
            sum += u64::from(pic.y[y * pic.width + x]);
            n += 1;
        }
    }
    sum as f64 / n as f64
}

#[test]
fn real_libaom_roundtrip_full_range_and_activemap_key_delta_reset() {
    // Exercise both 16-aligned (128x128) and non-16-aligned (72x50) dimensions.
    for (w, h) in [(128u32, 128u32), (72u32, 50u32)] {
        let shape = Shape {
            width: w,
            height: h,
        };
        let stream = Stream::new(shape, NonZeroUsize::new(4).unwrap()).unwrap();
        let mut buf = I420::new(w as usize, h as usize);
        // Frame 0 (Key): uniform dark gray (Y = 20, full range).
        fill_rect(&mut buf, 0, 0, w as usize, h as usize, 20);
        fn planes(b: &I420) -> Planes<'_> {
            Planes {
                y: b.y(),
                u: b.u(),
                v: b.v(),
                stride_y: b.stride_y(),
                stride_uv: b.stride_uv(),
            }
        }

        let mut dec = TestDecoder::open();
        let mut out = Vec::new();
        let mut enc = Encoder::start(&stream, &planes(&buf), &mut out).unwrap();
        let pic0 = dec.decode(&out);
        assert_eq!((pic0.width, pic0.height), (w as usize, h as usize));
        // Verify full-range BT.601 + BT.709 primaries + sRGB transfer CICP tags round-trip!
        assert_eq!(pic0.cp, super::ffi::AOM_CICP_CP_BT_709);
        assert_eq!(pic0.tc, super::ffi::AOM_CICP_TC_SRGB);
        assert_eq!(pic0.mc, super::ffi::AOM_CICP_MC_BT_601);
        assert_eq!(pic0.range, super::ffi::AOM_CR_FULL_RANGE);
        assert!((avg_rect(&pic0, 0, 0, w as usize, h as usize) - 20.0).abs() <= 2.0);

        // Frame 1 (DeltaActive): update ONLY top-left [0..32, 0..32) to bright white (Y = 245).
        fill_rect(&mut buf, 0, 0, 32, 32, 245);
        let mut map = ActiveMap::new(w, h);
        map.mark_rect(0, 0, 32, 32);
        out.clear();
        let coding1 = enc
            .encode(
                &planes(&buf),
                FrameCoding::DeltaActive(map.as_ref()),
                &mut out,
            )
            .unwrap();
        assert_eq!(coding1, Coding::Delta);
        let pic1 = dec.decode(&out);
        assert!((avg_rect(&pic1, 2, 2, 30, 30) - 245.0).abs() <= 4.0);
        assert!((avg_rect(&pic1, 36, 36, w as usize, h as usize) - 20.0).abs() <= 2.0);

        // Frame 2 (DeltaActive): update ONLY bottom-right [32..w, 32..h) to mid-gray (Y = 140).
        fill_rect(&mut buf, 32, 32, w as usize, h as usize, 140);
        map.clear();
        map.mark_rect(32, 32, w, h);
        out.clear();
        let coding2 = enc
            .encode(
                &planes(&buf),
                FrameCoding::DeltaActive(map.as_ref()),
                &mut out,
            )
            .unwrap();
        assert_eq!(coding2, Coding::Delta);
        let pic2 = dec.decode(&out);
        assert!((avg_rect(&pic2, 2, 2, 30, 30) - 245.0).abs() <= 4.0);
        assert!((avg_rect(&pic2, 36, 36, w as usize, h as usize) - 140.0).abs() <= 4.0);

        // Frame 3 (Key): repaint ENTIRE image to Y = 80 and verify active map was reset!
        // If stale active map from Frame 2 leaked, [0..32, 0..32) would stay stuck at 245.
        fill_rect(&mut buf, 0, 0, w as usize, h as usize, 80);
        out.clear();
        let coding3 = enc
            .encode(&planes(&buf), FrameCoding::Key, &mut out)
            .unwrap();
        assert_eq!(coding3, Coding::Key);
        let pic3 = dec.decode(&out);
        assert!(
            (avg_rect(&pic3, 2, 2, 30, 30) - 80.0).abs() <= 3.0,
            "keyframe left stale active-map region on {w}x{h}"
        );
        assert!((avg_rect(&pic3, 36, 36, w as usize, h as usize) - 80.0).abs() <= 3.0);
    }
}

#[test]
fn encoder_rejects_short_planes_or_invalid_strides_without_ub() {
    let shape = Shape {
        width: 64,
        height: 64,
    };
    let stream = Stream::new(shape, NonZeroUsize::MIN).unwrap();
    let short_y = vec![0u8; 64 * 63];
    let full_y = vec![0u8; 64 * 64];
    let full_uv = vec![128u8; 32 * 32];
    let short_uv = vec![128u8; 32 * 31];
    let mut out = Vec::new();

    assert!(Encoder::start(
        &stream,
        &Planes {
            y: &short_y,
            u: &full_uv,
            v: &full_uv,
            stride_y: 64,
            stride_uv: 32,
        },
        &mut out
    )
    .is_err());

    assert!(Encoder::start(
        &stream,
        &Planes {
            y: &full_y,
            u: &short_uv,
            v: &full_uv,
            stride_y: 64,
            stride_uv: 32,
        },
        &mut out
    )
    .is_err());

    assert!(Encoder::start(
        &stream,
        &Planes {
            y: &full_y,
            u: &full_uv,
            v: &full_uv,
            stride_y: 32,
            stride_uv: 32,
        },
        &mut out
    )
    .is_err());
}

#[test]
fn high_bitrate_burst_at_level_5_1_does_not_abort_decoder_model() {
    // Regression test for libaom av1/encoder/level.c decoder_model_process_frame assert(0):
    // encoding rapid high-entropy 2064x2108 @ 120 fps (Level 5.1) frames at fixed QUANTISER=4
    // bursts far above Level 5.1 Main-tier MaxBitrate and must never abort or error.
    let shape = Shape {
        width: 2064,
        height: 2108,
    };
    let stream = Stream::new(shape, NonZeroUsize::new(16).unwrap()).unwrap();
    assert_eq!(stream.codec(), "av01.0.13M.08");

    let mut buf = I420::new(shape.width as usize, shape.height as usize);
    let mut rng = Xorshift::new(0x9e37_79b9_7f4a_7c15);
    let mut fill_noise = |b: &mut I420| {
        for chunk in b.y_mut().as_chunks_mut::<8>().0 {
            *chunk = rng.next().to_le_bytes();
        }
        for chunk in b.u_mut().as_chunks_mut::<8>().0 {
            *chunk = rng.next().to_le_bytes();
        }
        for chunk in b.v_mut().as_chunks_mut::<8>().0 {
            *chunk = rng.next().to_le_bytes();
        }
    };

    fill_noise(&mut buf);
    let mut out = Vec::with_capacity(1 << 20);
    fn planes(b: &I420) -> Planes<'_> {
        Planes {
            y: b.y(),
            u: b.u(),
            v: b.v(),
            stride_y: b.stride_y(),
            stride_uv: b.stride_uv(),
        }
    }
    let mut enc = Encoder::start(&stream, &planes(&buf), &mut out).unwrap();
    assert!(!out.is_empty());

    for _ in 0..8 {
        fill_noise(&mut buf);
        out.clear();
        let coding = enc
            .encode(&planes(&buf), FrameCoding::DeltaFull, &mut out)
            .unwrap();
        assert_eq!(coding, Coding::Delta);
        assert!(!out.is_empty());
    }
}
