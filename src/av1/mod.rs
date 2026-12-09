//! Desktop AV1 encoding through libaom's one-pass realtime screen-content encoder.
//!
//! Every frame is coded whole at one fixed quantiser (`QUANTISER`), predicted from the
//! previous frame, with keyframes emitted only on stream start or viewer resync.

mod color;
mod config;
mod context;
mod encoder;
mod obu;
#[cfg(test)]
mod tests;

pub(crate) mod ffi {
    include!(concat!(env!("OUT_DIR"), "/aom.rs"));
}

pub use config::{Level, Shape, Stream, Unleveled};
pub use encoder::{Encoder, Failed, Planes};
pub use obu::{undelimited, Configuration, Undelimited, TEMPORAL_DELIMITER};
