//! AV1 level selection, tile geometry, and fixed screen-content tuning parameters.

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

/// One row of AV1 Annex A's level table (Main tier).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Row {
    pub(crate) level: Level,
    pub(crate) picture: u64,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) display_rate: u64,
    pub(crate) tile_columns: u32,
}

pub(crate) const LEVELS: [Row; 7] = [
    row(4, 665_856, 4_352, 2_448, 19_975_680, 6),
    row(5, 1_065_024, 5_504, 3_096, 31_950_720, 6),
    row(8, 2_359_296, 6_144, 3_456, 70_778_880, 8),
    row(9, 2_359_296, 6_144, 3_456, 141_557_760, 8),
    row(12, 8_912_896, 8_192, 4_352, 267_386_880, 8),
    row(13, 8_912_896, 8_192, 4_352, 534_773_760, 8),
    row(16, 35_651_584, 16_384, 8_704, 1_069_547_520, 16),
];

const fn row(
    level: u8,
    picture: u64,
    width: u32,
    height: u32,
    display_rate: u64,
    tile_columns: u32,
) -> Row {
    Row {
        level: Level(level),
        picture,
        width,
        height,
        display_rate,
        tile_columns,
    }
}

/// Fixed 64x64 superblocks (`AV1E_SET_SUPERBLOCK_SIZE`), bounding tile columns.
pub(crate) const SUPERBLOCK: u32 = 64;
pub(crate) const SUPERBLOCK_SIZE: ffi::AomSuperblockSize = ffi::AOM_SUPERBLOCK_SIZE_64X64;

/// Realtime speed (cpu-used 10: fast forced keyframes + deltas).
pub(crate) const SPEED: c_int = 10;

/// Fixed quantiser (0..=63; `base_q_idx` 80) for crisp text without rate-control pumping.
pub(crate) const QUANTISER: u32 = 20;

/// Screen-content tools: palette enabled, intra block copy disabled (avoids MT corruption).
pub(crate) const PALETTE: c_int = 1;
pub(crate) const INTRA_BLOCK_COPY: c_int = 0;

/// Disable per-superblock RD cost table refills (3 = off).
pub(crate) const COST_UPDATES: c_int = 3;

/// Disable reference motion vector projection (`AV1E_SET_ENABLE_REF_FRAME_MVS`).
pub(crate) const REFERENCE_MOTION_VECTORS: c_int = 0;

/// A stream of a shape no AV1 level of `LEVELS` holds at `video::FRAMERATE`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Unleveled(pub Shape);

/// How a stream is coded, fixed by its shape and core budget: level, tile columns, threads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stream {
    pub shape: Shape,
    pub(crate) level: Level,
    pub(crate) log2_tiles: u32,
    pub threads: u32,
}

impl Stream {
    /// Picks the lowest AV1 level, tile column count, and thread count for `shape` and `cores`.
    pub fn new(shape: Shape, cores: std::num::NonZeroUsize) -> Result<Stream, Unleveled> {
        let row = Row::of(shape)?;
        let columns = row.tile_columns.min(shape.width.div_ceil(SUPERBLOCK));
        let log2_tiles = columns.ilog2();
        let threads = (1usize << log2_tiles).min(cores.get()) as u32;
        Ok(Stream {
            shape,
            level: row.level,
            log2_tiles,
            threads,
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
        let rate = picture * u64::from(crate::video::FRAMERATE);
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
