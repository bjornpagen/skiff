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

#[cfg(test)]
pub use config::{Level, Unleveled};
pub use config::{Shape, Stream};
pub use encoder::{Encoder, Failed, Planes};
#[cfg(test)]
pub use obu::{undelimited, Undelimited, TEMPORAL_DELIMITER};
