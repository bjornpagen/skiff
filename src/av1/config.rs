//! AV1 level selection (Annex A.3 Main tier), orientation-aware 2D tiling, and empirically
//! verified realtime screen-content encoder tuning.

use super::ffi;
use crate::protocol::Codec;
use std::ffi::c_int;

/// A stream's pictures: their size. Every stream runs at most at `video::FRAMERATE`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shape {
    pub width: u32,
    pub height: u32,
}

/// An AV1 level: its `seq_level_idx`, as the sequence header and codec string carry it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Level(pub(crate) u8);

impl Level {
    /// Its `seq_level_idx`, as `av1C` carries it.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn index(self) -> u8 {
        self.0
    }
}

/// One row of AV1 Annex A.3's level table (Main tier).
///
/// @limitKind published
/// @owner Alliance for Open Media AV1 Bitstream & Decoding Process Specification v1.0.0 (Annex A.3)
/// @unit samples / pixels / samples-per-second / tiles
/// @scope maximum picture size, width, height, display sample rate, tile columns, and total tiles per level
/// @constraint protocol constant
/// @source https://aomediacodec.github.io/av1-spec/#levels
/// @quote Annex A.3 Levels: MaxPicSize, MaxHSize, MaxVSize, MaxDisplayRate, MaxTileCols, MaxTiles
/// @verified 2026-12-09
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Row {
    pub(crate) level: Level,
    pub(crate) picture: u64,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) display_rate: u64,
    pub(crate) tile_columns: u32,
    pub(crate) max_tiles: u32,
}

pub(crate) const LEVELS: [Row; 11] = [
    row(4, 665_856, 4_352, 2_448, 19_975_680, 6, 16), // 3.0
    row(5, 1_065_024, 5_504, 3_096, 31_950_720, 6, 16), // 3.1
    row(8, 2_359_296, 6_144, 3_456, 70_778_880, 8, 32), // 4.0
    row(9, 2_359_296, 6_144, 3_456, 141_557_760, 8, 32), // 4.1
    row(12, 8_912_896, 8_192, 4_352, 267_386_880, 8, 64), // 5.0
    row(13, 8_912_896, 8_192, 4_352, 534_773_760, 8, 64), // 5.1
    row(14, 8_912_896, 8_192, 4_352, 1_069_547_520, 8, 64), // 5.2
    row(16, 35_651_584, 16_384, 8_704, 1_069_547_520, 16, 128), // 6.0
    row(17, 35_651_584, 16_384, 8_704, 2_139_095_040, 16, 128), // 6.1
    row(18, 35_651_584, 16_384, 8_704, 4_278_190_080, 16, 128), // 6.2
    row(19, 35_651_584, 16_384, 8_704, 4_278_190_080, 16, 128), // 6.3 (higher bitrate tier)
];

const fn row(
    level: u8,
    picture: u64,
    width: u32,
    height: u32,
    display_rate: u64,
    tile_columns: u32,
    max_tiles: u32,
) -> Row {
    Row {
        level: Level(level),
        picture,
        width,
        height,
        display_rate,
        tile_columns,
        max_tiles,
    }
}

/// Fixed 64x64 superblocks (`AV1E_SET_SUPERBLOCK_SIZE`), bounding tile geometry.
pub(crate) const SUPERBLOCK: u32 = 64;
pub(crate) const SUPERBLOCK_SIZE: ffi::AomSuperblockSize = ffi::AOM_SUPERBLOCK_SIZE_64X64;

/// AV1 specification maximum width of a single tile (`MAX_TILE_WIDTH = 4096`).
///
/// @limitKind published
/// @owner Alliance for Open Media AV1 Bitstream & Decoding Process Specification v1.0.0 (§6.8.14)
/// @unit pixels
/// @scope width of any single AV1 tile column
/// @constraint protocol constant
/// @source https://aomediacodec.github.io/av1-spec/#tile-info-syntax
/// @quote MAX_TILE_WIDTH = 4096
/// @verified 2026-12-09
const MAX_TILE_WIDTH: u32 = 4096;

/// AV1 specification maximum log2 tile columns or rows (`MAX_TILE_COLS = MAX_TILE_ROWS = 64`).
///
/// @limitKind published
/// @owner Alliance for Open Media AV1 Bitstream & Decoding Process Specification v1.0.0 (§6.8.14)
/// @unit log2 tiles
/// @scope `AV1E_SET_TILE_COLUMNS` and `AV1E_SET_TILE_ROWS` parameters
/// @constraint protocol constant
/// @source https://aomediacodec.github.io/av1-spec/#tile-info-syntax
/// @quote MAX_TILE_COLS = 64, MAX_TILE_ROWS = 64
/// @verified 2026-12-09
const MAX_LOG2_TILES: u32 = 6;

/// Minimum tile width/height in 64x64 superblocks (`4 * 64 = 256` px) before splitting further.
///
/// @limitKind measured
/// @owner skiff: src/av1/config.rs (Tiling::for_stream)
/// @unit superblocks (64 px each)
/// @scope minimum tile column width and tile row height when choosing 2D tile counts
/// @evidence live metis-box `skiff stats` on iPad Pro 13" M5 portrait + keyboard (2064x2070, 2026-12-09)
/// @observed 2026-12-09 America/Chicago
/// @environment AWS r9gd.16xlarge (64-core Neoverse-V3), Ubuntu 26.04, libaom 3.13.1,
///   `SPEED = 10`, `QUANTISER = 4`, `ROW_MT = 0`, `MAX_ENCODE_THREADS = 16`
/// @workload interactive terminal/Claude Code sessions at 2064x2070 (iPadOS on-screen keyboard open)
/// @result at 5 superblocks (320 px), `2064 / 320 = 6` and `2070 / 320 = 6` both floored to 4,
///   limiting 2064x2070 to 4x4 = 16 tiles (1 tile/thread) and producing a 3.6% >8.33 ms encode
///   tail (`p99 = 17.41 ms`) when hot text tiles straggled; lowering to 4 superblocks (256 px,
///   4 full 64x64 superblocks) allows 8 divisions along 2064/2070 px -> 4x8 = 32 tiles (2 tiles
///   per thread on 16 threads) for lock-free tile-MT work stealing
/// @decision set `MIN_TILE_SUPERBLOCKS = 4` (256 px) paired with `MAX_TILES_FOR_THREADS = 32`
/// @revalidate if libaom upgrades or typical viewport sizes drop below 2048 px
const MIN_TILE_SUPERBLOCKS: u32 = 4;
const MIN_TILE_SIDE: u32 = MIN_TILE_SUPERBLOCKS * SUPERBLOCK;

/// Realtime speed (`AOME_SET_CPUUSED = 10`).
///
/// @limitKind measured
/// @owner skiff: src/av1/config.rs (`SPEED`)
/// @unit libaom cpu-used level (0..=12 in AOM_USAGE_REALTIME)
/// @scope encoder speed-vs-quality operating point for every frame
/// @evidence arm64 NEON libaom 3.13/3.15 screen-content sweep at 2064x2752 (2026-12-09)
/// @observed 2026-12-09 America/Chicago
/// @environment arm64 NEON libaom realtime screen content (`AOM_CONTENT_SCREEN`, 64x64 SB)
/// @workload 2064x2752 desktop frames (keyframe + scroll/edit deltas) across cpu-used 9, 10, 11
/// @result cpu=9 hits a ~6x keyframe latency cliff; cpu=11 degrades PSNR and scroll time;
///   cpu=10 stays under the 8.33 ms (120 fps) budget with crisp text
/// @decision keep cpu-used = 10
/// @revalidate a libaom major upgrade or architecture switch
pub(crate) const SPEED: c_int = 10;

/// Fixed quantiser (`rc_min_quantizer = rc_max_quantizer = 4`, `base_q_idx = 16`).
///
/// @limitKind measured
/// @owner skiff: src/av1/config.rs (`QUANTISER`)
/// @unit libaom quantizer step (0..=63)
/// @scope constant quantizer for every frame (no rate-control pumping)
/// @evidence arm64 NEON libaom screen-content sweep at 2064x2752 (2026-12-09)
/// @observed 2026-12-09 America/Chicago
/// @environment arm64 NEON libaom realtime screen content (`SPEED = 10`, `ENABLE_CDEF = 0`)
/// @workload 2064x2752 desktop frames with crisp 1px text and UI chrome
/// @result q=4 (`base_q_idx = 16`) achieves 74.3 dB Y / 57.2 dB UV with max Y error 3
/// @decision set fixed quantiser to 4; revalidate against live Graviton5 encode p50/p99 under 8.33 ms
/// @revalidate live metis-box `skiff stats` encode latency if q=4 eats into 8.33 ms headroom (step to 6)
pub(crate) const QUANTISER: u32 = 4;

/// Screen-content tools: palette enabled, intra block copy disabled (avoids MT corruption).
pub(crate) const PALETTE: c_int = 1;
pub(crate) const INTRA_BLOCK_COPY: c_int = 0;

/// Disable per-superblock RD cost table refills (closed enum: 3 = off).
pub(crate) const COST_UPDATES: c_int = 3;

/// Disable reference motion vector projection (`AV1E_SET_ENABLE_REF_FRAME_MVS`).
pub(crate) const REFERENCE_MOTION_VECTORS: c_int = 0;

/// Disable CDEF in-loop filter (closed enum: 0 = disable).
/// At low fixed quantiser (`QUANTISER = 4`), CDEF yields 0.00 dB PSNR improvement while
/// costing 1-2 ms/frame and softening crisp 1px un-antialiased glyph edges.
pub(crate) const ENABLE_CDEF: c_int = 0;

/// Disable AV1 deblocking loop filter (`AV1E_SET_LOOPFILTER_CONTROL = 0`).
///
/// @limitKind measured
/// @owner skiff: src/av1/config.rs (`LOOPFILTER_CONTROL`)
/// @unit libaom loop-filter mode (0 = off, 1 = all frames, 2 = ref only, 3 = high motion)
/// @scope deblocking filter applied to every encoded desktop frame
/// @evidence Graviton5 (r9gd.16xlarge) libaom 3.13.1 sweep across 2752x2064, 2064x2752,
///   and 3024x1898 desktop workloads (2026-12-09)
/// @observed 2026-12-09 America/Chicago
/// @environment AWS r9gd.16xlarge (64-core Neoverse-V3), Ubuntu 26.04, libaom 3.13.1,
///   `SPEED = 10`, `QUANTISER = 4`, `ENABLE_CDEF = 0`
/// @workload tiny 32x32 deltas, 1200x1000 & 1400x1100 window drags (over flat teal and over
///   dense syntax-highlighted text), and full-screen scrolling
/// @result disabling loopfilter saves 3.7-10 ms/frame (tiny 6.0->3.6 ms, scroll 24.8->14.8 ms),
///   raises UV PSNR by +4.3 dB (54.6->58.9 dB; Y 74.1 dB, max err 4) by stopping deblocking
///   blur on 1px crisp text, and shrinks scroll frames 2.1-3.9x (13.6->3.7 KB) because the
///   reconstructed reference frame stays sharp for inter motion prediction
/// @decision set AV1E_SET_LOOPFILTER_CONTROL = 0
/// @revalidate if QUANTISER is raised above 16 where block boundaries become visible
pub(crate) const LOOPFILTER_CONTROL: c_int = 0;

/// Upper bound on libaom encoder threads (`g_threads`) across the 2D tile grid.
///
/// @limitKind measured
/// @owner skiff: src/av1/config.rs (`MAX_ENCODE_THREADS`)
/// @unit worker threads (caller + workers)
/// @scope `cfg.g_threads` for one `av1::Stream`
/// @evidence Graviton5 (r9gd.16xlarge) libaom 3.13.1 thread sweep at 8, 12, 16, 24, 32, 64
///   threads under load 293-388 (2026-12-09)
/// @observed 2026-12-09 America/Chicago
/// @environment AWS r9gd.16xlarge (64-core Neoverse-V3, 2 NUMA nodes x 32 cores), libaom 3.13.1
/// @workload 2752x2064, 2064x2752, and 3024x1898 keyframes, tiny deltas, window drags, and scroll
/// @result on 32 tiles (`8x4` / `4x8`), 16 threads (2 tiles/thread for lock-free work stealing)
///   beats 32 and 64 threads on tiny deltas (2.9-3.1 ms vs 3.6-4.0 ms) and drag p50/p95 across
///   all three resolutions (6.6-8.5 ms vs 9.4-12.9 ms) while halving involuntary preemptions
///   (261 vs 594) and fitting within one 32-core NUMA node's L3 cache
/// @decision cap encoder threads at 16 while keeping 32-tile grids on 64-core hosts
/// @revalidate on single-NUMA hardware or a libaom major upgrade
pub(crate) const MAX_ENCODE_THREADS: u32 = 16;

/// Target upper bound on total 2D tiles (`2 * MAX_ENCODE_THREADS = 32`, 2 tiles/thread).
///
/// @limitKind derived
/// @owner skiff: src/av1/config.rs (`MAX_TILES_FOR_THREADS`)
/// @unit tiles
/// @scope maximum total tiles selected by `Tiling::for_stream` (when level `MAX_TILE_WIDTH` permits)
/// @derivation `MAX_ENCODE_THREADS * 2`: provides 2 tiles per worker thread for lock-free
///   tile-MT work stealing (`row_mt = false`) without over-splitting 2064x2070 or 2064x2752 into
///   64 tiny tiles (4 tiles/thread) once `MIN_TILE_SUPERBLOCKS = 4`
/// @from MAX_ENCODE_THREADS
const MAX_TILES_FOR_THREADS: u32 = MAX_ENCODE_THREADS * 2;

/// Selective CDF probability update (closed enum: 2 = selectively update).
pub(crate) const CDF_UPDATE_MODE: c_int = 2;

/// A stream of a shape no AV1 level of `LEVELS` holds at `video::FRAMERATE`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Unleveled(pub Shape);

/// Orientation-aware 2D tile grid, thread budget, and row-MT selection derived from
/// `(shape, level, cores)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tiling {
    pub log2_cols: u32,
    pub log2_rows: u32,
    pub threads: u32,
    /// `false` (lock-free tile-MT) when `tiles >= threads * 2` (or single-threaded);
    /// `true` when resolution limits prevent `2 * threads` tiles so `<=16`-core hosts never
    /// suffer a single-tile straggler.
    pub row_mt: bool,
}

impl Tiling {
    pub const fn cols(self) -> u32 {
        1 << self.log2_cols
    }

    pub const fn rows(self) -> u32 {
        1 << self.log2_rows
    }

    #[cfg(test)]
    pub const fn tiles(self) -> u32 {
        1 << (self.log2_cols + self.log2_rows)
    }

    pub(crate) fn for_stream(shape: Shape, row: Row, cores: std::num::NonZeroUsize) -> Tiling {
        // AV1 spec requires each tile column <= MAX_TILE_WIDTH (4096 px).
        let min_cols = shape
            .width
            .div_ceil(MAX_TILE_WIDTH)
            .next_power_of_two()
            .min(row.tile_columns);
        let mut log2_cols = min_cols.trailing_zeros().min(MAX_LOG2_TILES);
        let mut log2_rows = 0u32;

        let max_cols = row
            .tile_columns
            .min((shape.width / MIN_TILE_SIDE).max(1))
            .max(1 << log2_cols)
            .min(1 << MAX_LOG2_TILES);
        let max_log2_cols = max_cols.ilog2();

        let max_rows = row
            .max_tiles
            .min((shape.height / MIN_TILE_SIDE).max(1))
            .min(1 << MAX_LOG2_TILES);
        let max_log2_rows = max_rows.ilog2();

        // Target 2 tiles per encoder thread (up to MAX_TILES_FOR_THREADS / level max_tiles)
        // so <=16-core hosts get lock-free tile-MT work stealing without single-tile stragglers.
        let max_threads = cores.get().min(MAX_ENCODE_THREADS as usize) as u32;
        let target_tiles = if max_threads <= 1 {
            1
        } else {
            (max_threads * 2)
                .min(MAX_TILES_FOR_THREADS)
                .min(row.max_tiles)
                .next_power_of_two()
        };
        let max_tiles = row.max_tiles.min(target_tiles).max(1 << log2_cols);

        // Greedily double whichever axis has the larger current tile span (`width/cols` vs
        // `height/rows`, compared exactly via `width * rows >= height * cols`) until tile
        // count reaches `max_tiles` or both axes reach their minimum tile side / level limits.
        while (1u32 << (log2_cols + log2_rows)) * 2 <= max_tiles {
            let can_col = log2_cols < max_log2_cols;
            let can_row = log2_rows < max_log2_rows;
            match (can_col, can_row) {
                (false, false) => break,
                (true, false) => log2_cols += 1,
                (false, true) => log2_rows += 1,
                (true, true) => {
                    let wider = u64::from(shape.width) * u64::from(1u32 << log2_rows)
                        >= u64::from(shape.height) * u64::from(1u32 << log2_cols);
                    if wider {
                        log2_cols += 1;
                    } else {
                        log2_rows += 1;
                    }
                }
            }
        }

        let tiles = 1u32 << (log2_cols + log2_rows);
        let threads = tiles.min(max_threads);
        let row_mt = threads > 1 && tiles < threads.saturating_mul(2);
        Tiling {
            log2_cols,
            log2_rows,
            threads,
            row_mt,
        }
    }
}

/// How a stream is coded, fixed by its shape and core budget: level, 2D tiling, and threads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stream {
    pub shape: Shape,
    pub(crate) level: Level,
    pub tiling: Tiling,
}

impl Stream {
    /// Picks the lowest AV1 level, balanced 2D tile grid, and thread count for `shape` and `cores`.
    pub fn new(shape: Shape, cores: std::num::NonZeroUsize) -> Result<Stream, Unleveled> {
        let row = Row::of(shape)?;
        let tiling = Tiling::for_stream(shape, row, cores);
        Ok(Stream {
            shape,
            level: row.level,
            tiling,
        })
    }

    /// Like [`Stream::new`], clamping dimensions exceeding the largest representable AV1
    /// Annex A level (e.g. Xorg `32767x32767` or multi-monitor desktops) so startup never
    /// fails with [`Unleveled`].
    pub fn clamped(shape: Shape, cores: std::num::NonZeroUsize) -> Stream {
        if let Ok(stream) = Stream::new(shape, cores) {
            return stream;
        }
        let top = *LEVELS.last().expect("LEVELS is non-empty");
        let max_samples = top
            .picture
            .min(top.display_rate / u64::from(crate::video::FRAMERATE));
        let mut w = shape.width.clamp(2, top.width) & !1;
        let mut h = shape.height.clamp(2, top.height) & !1;
        if u64::from(w) * u64::from(h) > max_samples {
            let scale = (max_samples as f64 / (f64::from(w) * f64::from(h))).sqrt();
            w = ((f64::from(w) * scale).floor() as u32 & !1).clamp(2, top.width);
            h = ((f64::from(h) * scale).floor() as u32 & !1).clamp(2, top.height);
            while u64::from(w) * u64::from(h) > max_samples {
                if w >= h && w > 2 {
                    w -= 2;
                } else if h > 2 {
                    h -= 2;
                } else {
                    break;
                }
            }
        }
        let clamped_shape = Shape {
            width: w,
            height: h,
        };
        Stream::new(clamped_shape, cores).unwrap_or_else(|_| Stream {
            shape: clamped_shape,
            level: top.level,
            tiling: Tiling::for_stream(clamped_shape, top, cores),
        })
    }

    /// WebCodecs AV1 codec string (`av01.0.<level>M.08`).
    pub fn codec(&self) -> String {
        format!("av01.0.{:02}M.08", self.level.0)
    }

    /// Validated protocol [`Codec`] for this stream.
    pub fn protocol_codec(&self) -> Codec {
        Codec::parse(self.codec()).expect("av1::Stream::codec always matches WebCodecs AV1 pattern")
    }
}

impl Row {
    fn of(shape: Shape) -> Result<Row, Unleveled> {
        let picture = u64::from(shape.width) * u64::from(shape.height);
        let Some(rate) = picture.checked_mul(u64::from(crate::video::FRAMERATE)) else {
            return Err(Unleveled(shape));
        };
        LEVELS
            .iter()
            .find(|r| {
                picture <= r.picture
                    && shape.width <= r.width
                    && shape.height <= r.height
                    && rate <= r.display_rate
            })
            .copied()
            .ok_or(Unleveled(shape))
    }
}
