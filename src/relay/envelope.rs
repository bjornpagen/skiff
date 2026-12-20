//! Zero-copy protobuf envelope inspection and `ToPage` wrapping for `crate::protocol`.
//!
//! Binary WebSocket frames carry raw `FromPage` (browser -> relay) and `ToPage`
//! (relay -> browser). The relay inspects only the outer envelopes (`FromPage`, `Up`,
//! `Up.took`, `LaneOpening`, `Down`, `Frame.version`) and forwards raw payloads verbatim
//! without re-encoding or copying media/clipboard bodies.

use crate::protocol::{
    encode_to_page, encode_varint, Coding, Down, LaneOpening, MessageDecodeError, ProtocolError,
    RelayEnded, ToPage, WireMessage, MAX_MESSAGE,
};
use bytes::{Bytes, BytesMut};
use std::ops::RangeInclusive;

/// Failures in the relay's zero-copy parser. The public protocol keeps its
/// original string payload for callers that still use the compatibility API.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum EnvelopeError {
    #[error("{0}")]
    Protocol(#[from] ProtocolError),
    #[error("{0}")]
    Decode(#[from] MessageDecodeError),
    #[error("protobuf wire decode failed: {field} exceeds u32")]
    FieldRange {
        field: &'static str,
        value: u64,
        #[source]
        source: std::num::TryFromIntError,
    },
    #[error("protobuf wire decode failed: length exceeds usize")]
    Length(#[source] std::num::TryFromIntError),
    #[error("protobuf wire decode failed: multiple fields in oneof envelope")]
    MultipleFields,
    #[error("protobuf wire decode failed: field number 0 is invalid")]
    FieldZero,
    #[error("protobuf wire decode failed: unsupported protobuf wire type {0}")]
    UnsupportedWireType(u8),
    #[error("protobuf wire decode failed: wire type mismatch: got {got}, expected {want}")]
    WireType { got: u8, want: u8 },
    #[error("protobuf wire decode failed: truncated length-delimited field")]
    TruncatedField,
    #[error("protobuf wire decode failed: truncated varint")]
    TruncatedVarint,
}

fn field_u32(field: &'static str, value: u64) -> Result<u32, EnvelopeError> {
    u32::try_from(value).map_err(|source| EnvelopeError::FieldRange {
        field,
        value,
        source,
    })
}

/// Wire tags for `ToPage.down` (field 1, LEN) and `ToPage.frame` (field 2, LEN).
const TO_PAGE_DOWN_TAG: u8 = (1 << 3) | 2;
const TO_PAGE_FRAME_TAG: u8 = (2 << 3) | 2;

const UP_FIELD_TOOK: u32 = 10;
const UP_FIELD_AUDIO: u32 = 11;
const UP_FIELD_MIC: u32 = 12;
const DOWN_FIELD_OPEN: u32 = 1;
const DOWN_FIELD_ENDED: u32 = 6;

/// Validated zero-copy view of one binary `FromPage` WebSocket frame.
#[derive(Debug, PartialEq, Eq)]
pub enum PageFrame<'a> {
    /// Raw `Up` bytes to forward verbatim to the control stream, plus `Some(version)` if `Up::Took`.
    Up { raw: &'a [u8], took: Option<u32> },
    /// Validated raw `LaneOpening` bytes to forward verbatim to a newly opened lane socket.
    OpenLane { raw: &'a [u8] },
}

/// Classification of one framed `Down` message read from the control stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DownKind {
    Open,
    Ended,
    Other,
}

/// Parses a binary `FromPage` WebSocket frame without copying inner `Up` or `LaneOpening` payloads.
pub fn parse_from_page(bytes: &[u8]) -> Result<PageFrame<'_>, EnvelopeError> {
    let (field, payload) = read_single_len_field(bytes, "from_page.is", 1..=2)?;
    match field {
        1 => {
            let took = inspect_up_envelope(payload)?;
            Ok(PageFrame::Up { raw: payload, took })
        }
        2 => {
            // `LaneOpening::decode_typed` validates and volatile-zeroes both its temporary protobuf
            // capability buffer and the returned `Capability` on drop.
            let _validated = LaneOpening::decode_typed(payload)?;
            Ok(PageFrame::OpenLane { raw: payload })
        }
        0 | 3.. => Err(ProtocolError::UnknownField.into()),
    }
}

/// Validates the outer `Up` oneof envelope without copying inner payloads, returning
/// `Some(version)` when the message is `Up::Took`.
fn inspect_up_envelope(bytes: &[u8]) -> Result<Option<u32>, EnvelopeError> {
    const UP_FIELDS: RangeInclusive<u32> = 1..=15;
    if bytes.len() > MAX_MESSAGE {
        return Err(ProtocolError::OverMaxMessage {
            len: bytes.len() as u64,
        }
        .into());
    }
    if bytes.is_empty() {
        return Err(ProtocolError::MissingOneof("up.is").into());
    }
    let (field, wire_type, rest) = read_tag(bytes)?;
    if !UP_FIELDS.contains(&field) {
        return Err(ProtocolError::UnknownField.into());
    }
    let (took, trailing) = match field {
        UP_FIELD_AUDIO | UP_FIELD_MIC => {
            require_wire_type(wire_type, 0)?;
            let (v, trailing) = read_varint(rest)?;
            match v {
                1 | 2 => {}
                0 | 3.. => return Err(ProtocolError::UnknownField.into()),
            }
            (None, trailing)
        }
        UP_FIELD_TOOK => {
            require_wire_type(wire_type, 2)?;
            let (payload, trailing) = read_len_bytes(rest)?;
            (Some(inspect_took(payload)?), trailing)
        }
        1..=9 | 13..=15 => {
            require_wire_type(wire_type, 2)?;
            let (_payload, trailing) = read_len_bytes(rest)?;
            (None, trailing)
        }
        0 | 16.. => return Err(ProtocolError::UnknownField.into()),
    };
    if !trailing.is_empty() {
        let (next_field, _, _) = read_tag(trailing)?;
        if !UP_FIELDS.contains(&next_field) {
            return Err(ProtocolError::UnknownField.into());
        }
        return Err(EnvelopeError::MultipleFields);
    }
    Ok(took)
}

/// Inspects a framed `Down` payload from the control stream without copying its body.
/// Validates `Down::Ended` fully before classifying it as [`DownKind::Ended`].
pub fn inspect_down(bytes: &[u8]) -> Result<DownKind, EnvelopeError> {
    let (field, _payload) = read_single_len_field(bytes, "down.is", 1..=9)?;
    match field {
        DOWN_FIELD_OPEN => Ok(DownKind::Open),
        DOWN_FIELD_ENDED => {
            let _validated = Down::decode_typed(bytes)?;
            Ok(DownKind::Ended)
        }
        2..=5 | 7..=9 => Ok(DownKind::Other),
        0 | 10.. => Err(ProtocolError::UnknownField.into()),
    }
}

/// Zero-copy validation of a lane `Frame` message, returning its `version` without copying `av1`.
pub fn inspect_frame(bytes: &[u8]) -> Result<u32, EnvelopeError> {
    if bytes.len() > MAX_MESSAGE {
        return Err(ProtocolError::OverMaxMessage {
            len: bytes.len() as u64,
        }
        .into());
    }
    let mut rest = bytes;
    let (mut version, mut coding, mut pipe_us, mut av1_len) = (None, None, None, None);
    while !rest.is_empty() {
        let (field, wire_type, next) = read_tag(rest)?;
        rest = next;
        match field {
            1 => {
                require_wire_type(wire_type, 0)?;
                let (v, next) = read_varint(rest)?;
                rest = next;
                let v = field_u32("frame.version", v)?;
                version = Some(v);
            }
            2 => {
                require_wire_type(wire_type, 0)?;
                let (v, next) = read_varint(rest)?;
                rest = next;
                coding = Some(match v {
                    1 => Coding::Key,
                    2 => Coding::Delta,
                    0 | 3.. => return Err(ProtocolError::UnknownField.into()),
                });
            }
            3 => {
                require_wire_type(wire_type, 0)?;
                let (v, next) = read_varint(rest)?;
                rest = next;
                let v = field_u32("frame.pipe_us", v)?;
                pipe_us = Some(v);
            }
            4 => {
                require_wire_type(wire_type, 2)?;
                let (slice, next) = read_len_bytes(rest)?;
                rest = next;
                av1_len = Some(slice.len());
            }
            0 | 5.. => return Err(ProtocolError::UnknownField.into()),
        }
    }
    let version = version.ok_or(ProtocolError::MissingRequired("frame.version"))?;
    let _coding = coding.ok_or(ProtocolError::MissingRequired("frame.coding"))?;
    let _pipe_us = pipe_us.ok_or(ProtocolError::MissingRequired("frame.pipe_us"))?;
    match av1_len {
        None => Err(ProtocolError::MissingRequired("frame.av1").into()),
        Some(0) => Err(ProtocolError::InvalidLength("frame.av1").into()),
        Some(1..) => Ok(version),
    }
}

/// Wraps raw `Down` protobuf bytes verbatim in `ToPage.down` (field 1, LEN).
pub fn wrap_to_page_down(raw_down: &[u8]) -> Result<Bytes, ProtocolError> {
    wrap_to_page_field(TO_PAGE_DOWN_TAG, raw_down)
}

/// Wraps raw `Frame` protobuf bytes verbatim in `ToPage.frame` (field 2, LEN).
pub fn wrap_to_page_frame(raw_frame: &[u8]) -> Result<Bytes, ProtocolError> {
    wrap_to_page_field(TO_PAGE_FRAME_TAG, raw_frame)
}

/// Encodes `ToPage::LaneEnded`.
pub fn encode_lane_ended() -> Bytes {
    Bytes::from(encode_to_page(&ToPage::LaneEnded))
}

/// Encodes `ToPage::Ended(why)`.
pub fn encode_relay_ended(why: RelayEnded) -> Bytes {
    Bytes::from(encode_to_page(&ToPage::Ended(why)))
}

fn wrap_to_page_field(tag: u8, raw: &[u8]) -> Result<Bytes, ProtocolError> {
    let mut header = Vec::with_capacity(11);
    header.push(tag);
    encode_varint(raw.len() as u64, &mut header);
    let total = header.len().saturating_add(raw.len());
    if total > MAX_MESSAGE {
        return Err(ProtocolError::OverMaxMessage { len: total as u64 });
    }
    let mut out = BytesMut::with_capacity(total);
    out.extend_from_slice(&header);
    out.extend_from_slice(raw);
    Ok(out.freeze())
}

fn inspect_took(bytes: &[u8]) -> Result<u32, EnvelopeError> {
    let mut rest = bytes;
    let mut version = None;
    while !rest.is_empty() {
        let (field, wire_type, next) = read_tag(rest)?;
        rest = next;
        match field {
            1 => {
                require_wire_type(wire_type, 0)?;
                let (v, next) = read_varint(rest)?;
                rest = next;
                let v = field_u32("took.version", v)?;
                version = Some(v);
            }
            0 | 2.. => return Err(ProtocolError::UnknownField.into()),
        }
    }
    version.ok_or_else(|| ProtocolError::MissingRequired("took.version").into())
}

fn read_single_len_field<'a>(
    bytes: &'a [u8],
    oneof_name: &'static str,
    valid_fields: RangeInclusive<u32>,
) -> Result<(u32, &'a [u8]), EnvelopeError> {
    if bytes.len() > MAX_MESSAGE {
        return Err(ProtocolError::OverMaxMessage {
            len: bytes.len() as u64,
        }
        .into());
    }
    if bytes.is_empty() {
        return Err(ProtocolError::MissingOneof(oneof_name).into());
    }
    let (field, wire_type, rest) = read_tag(bytes)?;
    if !valid_fields.contains(&field) {
        return Err(ProtocolError::UnknownField.into());
    }
    require_wire_type(wire_type, 2)?;
    let (payload, trailing) = read_len_bytes(rest)?;
    if !trailing.is_empty() {
        let (next_field, _, _) = read_tag(trailing)?;
        if !valid_fields.contains(&next_field) {
            return Err(ProtocolError::UnknownField.into());
        }
        return Err(EnvelopeError::MultipleFields);
    }
    Ok((field, payload))
}

fn read_tag(input: &[u8]) -> Result<(u32, u8, &[u8]), EnvelopeError> {
    let (tag, rest) = read_varint(input)?;
    let tag = field_u32("protobuf tag", tag)?;
    let field = tag >> 3;
    let wire_type = (tag & 0x07) as u8;
    if field == 0 {
        return Err(EnvelopeError::FieldZero);
    }
    if !matches!(wire_type, 0 | 1 | 2 | 5) {
        return Err(EnvelopeError::UnsupportedWireType(wire_type));
    }
    Ok((field, wire_type, rest))
}

fn require_wire_type(got: u8, want: u8) -> Result<(), EnvelopeError> {
    match got == want {
        true => Ok(()),
        false => Err(EnvelopeError::WireType { got, want }),
    }
}

fn read_len_bytes(input: &[u8]) -> Result<(&[u8], &[u8]), EnvelopeError> {
    let (len, rest) = read_varint(input)?;
    let len = usize::try_from(len).map_err(EnvelopeError::Length)?;
    if rest.len() < len {
        return Err(EnvelopeError::TruncatedField);
    }
    Ok((&rest[..len], &rest[len..]))
}

fn read_varint(input: &[u8]) -> Result<(u64, &[u8]), EnvelopeError> {
    let mut value = 0u64;
    for i in 0..9 {
        let &byte = input.get(i).ok_or(EnvelopeError::TruncatedVarint)?;
        value |= u64::from(byte & 0x7F) << (i * 7);
        if byte < 0x80 {
            if i > 0 && byte == 0 {
                return Err(ProtocolError::OverlongVarint.into());
            }
            return Ok((value, &input[i + 1..]));
        }
    }
    let &tenth = input.get(9).ok_or(EnvelopeError::TruncatedVarint)?;
    if tenth != 0x01 {
        return Err(ProtocolError::OverlongVarint.into());
    }
    value |= u64::from(tenth) << 63;
    Ok((value, &input[10..]))
}
