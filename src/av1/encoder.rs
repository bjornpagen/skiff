//! Public `Encoder`, `Planes`, and `Failed` types over libaom's AV1 encoder context.

use super::config::Stream;
use super::context::Context;
use super::ffi;
use super::obu::Configuration;
use crate::protocol::Coding;
use std::sync::Arc;

/// Frame coding kind passed to [`Encoder::encode`].
pub trait Av1Coding: Copy + Eq {
    fn to_protocol(self) -> Coding;
    fn from_protocol(coding: Coding) -> Self;
}

impl Av1Coding for Coding {
    fn to_protocol(self) -> Coding {
        self
    }

    fn from_protocol(coding: Coding) -> Self {
        coding
    }
}

#[cfg(test)]
#[allow(dead_code)]
impl Av1Coding for crate::wire::Coding {
    fn to_protocol(self) -> Coding {
        match self {
            crate::wire::Coding::Key => Coding::Key,
            crate::wire::Coding::Delta => Coding::Delta,
        }
    }

    fn from_protocol(coding: Coding) -> Self {
        match coding {
            Coding::Key => crate::wire::Coding::Key,
            Coding::Delta => crate::wire::Coding::Delta,
        }
    }
}

/// Planes of an I420 picture handed to [`Encoder`].
pub struct Planes<'a> {
    pub y: &'a [u8],
    pub u: &'a [u8],
    pub v: &'a [u8],
    pub stride_y: usize,
    pub stride_uv: usize,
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
        ctx.encode((stream.shape, 0), first, Coding::Key, out)?;
        let sequence_header = ctx.sequence_header()?;
        Ok(Encoder {
            ctx,
            frame: 1,
            configuration: Arc::new(Configuration {
                shape: stream.shape,
                level: stream.level,
                sequence_header,
            }),
        })
    }

    /// Settled configuration of this stream.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn configuration(&self) -> &Arc<Configuration> {
        &self.configuration
    }

    /// Encodes `p` as a keyframe or delta, appending its AV1 temporal unit to `out`.
    pub fn encode<C: Av1Coding>(
        &mut self,
        p: &Planes<'_>,
        coding: C,
        out: &mut Vec<u8>,
    ) -> Result<C, Failed> {
        let at = (self.configuration.shape, self.frame);
        self.frame += 1;
        self.ctx
            .encode(at, p, coding.to_protocol(), out)
            .map(C::from_protocol)
    }
}
