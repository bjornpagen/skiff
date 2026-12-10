//! Public `Encoder`, `Planes`, `ActiveMapRef`, `FrameCoding`, and `Failed` types over
//! libaom's AV1 encoder context.

use super::config::Stream;
use super::context::Context;
use super::ffi;
use super::obu::Configuration;
use crate::protocol::Coding;
use std::sync::Arc;

/// Planes of an I420 picture handed to [`Encoder`].
pub struct Planes<'a> {
    pub y: &'a [u8],
    pub u: &'a [u8],
    pub v: &'a [u8],
    pub stride_y: usize,
    pub stride_uv: usize,
}

/// Borrowed 16x16 macroblock active map for a delta frame (`cells.len() == rows * cols`,
/// each byte `0` = unchanged/skip or `1` = active).
#[derive(Clone, Copy, Debug)]
pub struct ActiveMapRef<'a> {
    pub rows: u32,
    pub cols: u32,
    pub cells: &'a [u8],
}

/// Coding instruction for one frame handed to [`Encoder::encode`].
///
/// Keyframes and full deltas carry no active map by construction, making stale active maps
/// on keyframes unrepresentable.
#[derive(Clone, Copy, Debug)]
pub enum FrameCoding<'a> {
    /// Forced intra keyframe over the entire picture (active map explicitly disabled).
    Key,
    /// Inter-predicted delta over the entire picture (active map explicitly disabled).
    DeltaFull,
    /// Inter-predicted delta restricted to active 16x16 macroblocks (`AOME_SET_ACTIVEMAP`).
    DeltaActive(ActiveMapRef<'a>),
}

/// A libaom call that failed, or an encode invariant broken by the codec.
#[derive(Debug)]
pub struct Failed {
    what: &'static str,
    error: ffi::AomCodecErr,
}

impl Failed {
    pub(crate) fn new(what: &'static str, error: ffi::AomCodecErr) -> Self {
        Self { what, error }
    }
}

impl std::fmt::Display for Failed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "libaom {}: error {}", self.what, self.error)
    }
}

/// Live libaom AV1 encoder with its settled stream [`Configuration`].
pub struct Encoder {
    ctx: Context,
    frame: i64,
    configuration: Arc<Configuration>,
}

impl Encoder {
    /// Opens an encoder for `stream` and encodes `first` as its initial keyframe into `out`.
    pub fn start(
        stream: &Stream,
        first: &Planes<'_>,
        out: &mut Vec<u8>,
    ) -> Result<Encoder, Failed> {
        let mut ctx = Context::open(stream)?;
        ctx.encode((stream.shape, 0), first, FrameCoding::Key, out)?;
        #[cfg(test)]
        let sequence_header = ctx.sequence_header()?;
        Ok(Encoder {
            ctx,
            frame: 1,
            configuration: Arc::new(Configuration {
                shape: stream.shape,
                level: stream.level,
                #[cfg(test)]
                sequence_header,
            }),
        })
    }

    /// Settled configuration of this stream.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn configuration(&self) -> &Arc<Configuration> {
        &self.configuration
    }

    /// Encodes `p` according to `coding`, appending its AV1 temporal unit to `out`.
    pub fn encode(
        &mut self,
        p: &Planes<'_>,
        coding: FrameCoding<'_>,
        out: &mut Vec<u8>,
    ) -> Result<Coding, Failed> {
        let at = (self.configuration.shape, self.frame);
        self.frame += 1;
        self.ctx.encode(at, p, coding, out)
    }
}
