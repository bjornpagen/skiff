//! AV1 OBU framing helpers and stream configuration metadata.

use super::config::{Level, Shape};

/// A stream's decoder configuration: shape, level, and sequence header OBU.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Configuration {
    pub shape: Shape,
    #[cfg_attr(not(test), allow(dead_code))]
    pub level: Level,
    #[cfg_attr(not(test), allow(dead_code))]
    pub sequence_header: Vec<u8>,
}

/// The temporal delimiter OBU every temporal unit emitted by libaom begins with
/// (`obu_type = 2`, `obu_has_size_field = 1`, payload size 0).
#[cfg(test)]
pub const TEMPORAL_DELIMITER: [u8; 2] = [0x12, 0x00];

/// Bytes that do not begin with [`TEMPORAL_DELIMITER`].
#[cfg(test)]
#[derive(Debug, PartialEq, Eq)]
pub struct Undelimited;

/// Strips the leading [`TEMPORAL_DELIMITER`] OBU from an AV1 temporal unit.
#[cfg(test)]
pub fn undelimited(unit: &bytes::Bytes) -> Result<bytes::Bytes, Undelimited> {
    match unit.starts_with(&TEMPORAL_DELIMITER) {
        true => Ok(unit.slice(TEMPORAL_DELIMITER.len()..)),
        false => Err(Undelimited),
    }
}
