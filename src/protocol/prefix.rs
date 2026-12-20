//! Allocation-free framing shared by the daemon and the native viewer.
//! The caller applies its message-specific limit before allocating a body.

/// Maximum length of a canonical framed length-prefix varint in bytes (5 bytes).
pub const MAX_VARINT_BYTES: usize = 5;

pub(super) struct Overlong;

/// Outcome of attempting to decode a canonical varint length prefix from a buffer.
pub(super) enum VarintStep {
    NeedMore,
    Ready { value: u64, consumed: usize },
}

pub(super) fn parse(buf: &[u8]) -> Result<VarintStep, Overlong> {
    let mut value: u64 = 0;
    for (i, &byte) in buf.iter().enumerate() {
        if byte < 0x80 {
            // Multi-byte varint ending in 0x00 is non-canonical (overlong).
            if i > 0 && byte == 0 {
                return Err(Overlong);
            }
            value |= u64::from(byte) << (i * 7);
            return Ok(VarintStep::Ready {
                value,
                consumed: i + 1,
            });
        }
        if i + 1 >= MAX_VARINT_BYTES {
            // 5th byte still has the continuation bit set (>5-byte varint).
            return Err(Overlong);
        }
        value |= u64::from(byte & 0x7F) << (i * 7);
    }
    Ok(VarintStep::NeedMore)
}
