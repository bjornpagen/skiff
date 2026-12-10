//! Desktop AV1 encoding through libaom's one-pass realtime screen-content encoder.
//!
//! Every frame is coded at one fixed quantiser (`QUANTISER`), predicted from the previous
//! frame (using exact 16x16 active maps on partial deltas), with keyframes emitted only on
//! stream start or viewer resync.

mod color;
mod config;
mod context;
mod encoder;
mod obu;
#[cfg(test)]
mod tests;

#[cfg_attr(not(test), allow(dead_code))]
pub(crate) mod ffi {
    include!(concat!(env!("OUT_DIR"), "/aom.rs"));
}

#[cfg(test)]
pub use config::{Level, Unleveled};
pub use config::{Shape, Stream};
pub use context::ACTIVE_MAP_BLOCK;
pub use encoder::{ActiveMapRef, Encoder, Failed, FrameCoding, Planes};
#[cfg(test)]
pub use obu::{undelimited, Undelimited, TEMPORAL_DELIMITER};
