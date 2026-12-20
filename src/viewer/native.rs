//! Leaf static library. No daemon, graphics, Tokio or allocator on the phone.
#![cfg_attr(not(test), no_std)]
#[path = "core.rs"]
mod policy;

#[path = "../protocol/prefix.rs"]
mod prefix;

/// Up to five bytes in wire order, starting with the low byte. No untrusted
/// pointer, alignment assumption or heap allocation in either direction.
#[no_mangle]
pub extern "C" fn skiff_frame_length_v1(bytes: u64, count: u32) -> u64 {
    if count as usize > prefix::MAX_VARINT_BYTES {
        return u64::MAX;
    }
    match prefix::parse(&bytes.to_le_bytes()[..count as usize]) {
        Ok(prefix::VarintStep::NeedMore) => 0,
        Ok(prefix::VarintStep::Ready { value, consumed }) => (value << 8) | consumed as u64,
        Err(prefix::Overlong) => u64::MAX,
    }
}

#[cfg(test)]
mod tests {
    use super::skiff_frame_length_v1 as parse;
    #[test]
    fn prefixes_are_bounded_and_canonical() {
        assert_eq!(parse(0, 0), 0);
        assert_eq!(parse(0, 1), 1);
        assert_eq!(parse(0x80, 1), 0);
        assert_eq!(parse(0x80, 2), u64::MAX);
        assert_eq!(parse(0x180, 2), (128 << 8) | 2);
        assert_eq!(parse(0x7f_ffff_ffff, 5), (((1u64 << 35) - 1) << 8) | 5);
        assert_eq!(parse(u64::MAX, 5), u64::MAX);
        assert_eq!(parse(0, 6), u64::MAX);
    }
}
