//! Strict representation-first protobuf boundary for `proto/skiff.proto`.
//!
//! Every message crossing a socket or WebSocket is decoded once here into domain types
//! whose invariants hold by construction: unknown fields (including unknown closed-enum
//! tags) are rejected recursively at every nesting level, and every boundary invariant
//! (16 MiB total `Selection` payload, strict `http://`/`https://` `Url`, canonical
//! <= 5-byte varint length prefix bounded by per-message limits and [`MAX_MESSAGE`]) is
//! enforced at decode time.

mod codec_decode;
mod codec_encode;
#[cfg(test)]
mod fixtures;
mod types;
mod uri;

pub use crate::keys::KeyUsage;
pub use types::*;

include!("../proto/digest.rs");

/// Maximum length of a local control-socket `Opening` message (16 KiB).
pub const MAX_OPENING: usize = 16 * 1024;

/// Maximum length of a video lane `LaneOpening` handshake message (256 B).
pub const MAX_LANE_OPENING: usize = 256;

/// Maximum length of a viewer-to-daemon `Up` control message (17 MiB: 16 MiB Selection + framing).
pub const MAX_UP: usize = 17 * 1024 * 1024;

/// Maximum wire message or framed payload size in bytes (64 MiB).
pub const MAX_MESSAGE: usize = 64 * 1024 * 1024;

/// Maximum length of a canonical framed length-prefix varint in bytes (5 bytes).
pub const MAX_VARINT_BYTES: usize = 5;

/// Capacity threshold above which a drained [`Framer`] shrinks its buffer back down.
const FRAMER_SHRINK_CAP: usize = 64 * 1024;

/// Maximum combined payload bytes across all representations in a [`Selection`] (16 MiB).
pub const MAX_SELECTION_BYTES: usize = 16 << 20;

/// Maximum UTF-8 byte length of a [`SurfaceShow`] origin label.
pub const MAX_SURFACE_ORIGIN_BYTES: usize = 128;

/// Capability byte length (256 bits).
pub const CAPABILITY_LEN: usize = 32;

/// SHA-256 schema digest byte length.
pub const SCHEMA_DIGEST_LEN: usize = 32;

/// Why wire bytes or a domain constructor were refused at the protocol boundary.
///
/// Each variant corresponds 1-to-1 with `skiff.fixtures.RefusalRule`.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ProtocolError {
    /// Framed input ended before a complete length prefix or payload.
    #[error("framed message ended early")]
    Truncated,
    /// Framed length-prefix varint is non-canonical or exceeds 5 bytes.
    #[error("overlong or non-canonical varint")]
    OverlongVarint,
    /// Message or framed length exceeds [`MAX_MESSAGE`] (64 MiB).
    #[error("message length {len} exceeds max {}", MAX_MESSAGE)]
    OverMaxMessage { len: u64 },
    /// Raw protobuf wire decoding failed.
    #[error("protobuf wire decode failed: {0}")]
    WireDecode(String),
    /// An unknown field or unknown closed-enum value was present anywhere in the message.
    #[error("unknown field or closed enum value")]
    UnknownField,
    /// A required `oneof` was unset.
    #[error("missing required oneof: {0}")]
    MissingOneof(&'static str),
    /// A required field was unset.
    #[error("missing required field: {0}")]
    MissingRequired(&'static str),
    /// A numeric field fell outside its permitted range.
    #[error("value out of range: {0}")]
    OutOfRange(&'static str),
    /// A string, bytes, or repeated field fell outside its permitted length or count.
    #[error("invalid length: {0}")]
    InvalidLength(&'static str),
    /// A string field failed its required pattern (`Open.codec` or `Representation.mime`).
    #[error("invalid pattern: {0}")]
    InvalidPattern(&'static str),
    /// A repeated field with `unique = true` contained a duplicate item.
    #[error("duplicate item in {0}")]
    DuplicateItem(&'static str),
    /// `CursorImage.bgra` length did not equal `width * height * 4`.
    #[error("cursor bgra does not match width*height*4")]
    CursorPixels,
    /// `CursorImage` hot spot fell outside `0..width` x `0..height`.
    #[error("cursor hot spot is outside the image")]
    CursorHot,
    /// `Selection` contained duplicate MIME types.
    #[error("duplicate MIME type in selection")]
    SelectionUnique,
    /// Total byte length across `Selection.representations` exceeded 16 MiB.
    #[error("selection total {total} bytes exceeds {}", MAX_SELECTION_BYTES)]
    SelectionTooLarge { total: usize },
    /// `Representation` payload kind did not match `mime.starts_with("text/")`.
    #[error("text/ MIME must carry UTF-8 text; other MIME must carry bytes")]
    RepresentationText,
    /// `Url.raw` scheme was neither lowercase `http://` nor `https://`.
    #[error("url scheme must be http:// or https://")]
    UrlScheme,
    /// `Url.raw` was not a valid printable-ASCII HTTP/HTTPS URL.
    #[error("url is not a valid http/https URL")]
    UrlInvalid,
    /// `Url.raw` had an empty host.
    #[error("url must have a non-empty host")]
    UrlWithoutHost,
    /// `PointerMove.buttons` or `PointerButtons.buttons` listed the same button more than once.
    #[error("duplicate button in pointer event")]
    PointerButtonsUnique,
    /// `ScrollMove` had `(0, 0)` delta.
    #[error("continuous scroll move must be non-zero")]
    ScrollMoveEmpty,
    /// `DiscreteScroll` had `(0, 0)` delta.
    #[error("discrete scroll must move")]
    DiscreteScrollEmpty,
    /// `TextCommit.text` contained a NUL (`\0`) byte.
    #[error("committed text contains NUL")]
    TextCommitNul,
    /// `AudioPacket.samples` was not one of `[120, 240, 480, 960, 1920, 2880]`.
    #[error("unsupported 48 kHz Opus samples: {0}")]
    AudioSamples(u32),
    /// `TabletPoses.buttons` or `TabletButtons.buttons` listed the same tablet button more than once.
    #[error("duplicate button in tablet update")]
    TabletButtonsUnique,
    /// `Deliver.text` contained a NUL (`\0`) byte.
    #[error("delivered text contains NUL")]
    DeliverTextNul,
}

// ---------------------------------------------------------------------------
// Canonical base-128 varint framing for byte streams.

/// Appends the canonical unsigned base-128 varint encoding of `value` to `out`.
pub fn encode_varint(mut value: u64, out: &mut Vec<u8>) {
    while value >= 0x80 {
        out.push((value as u8 & 0x7F) | 0x80);
        value >>= 7;
    }
    out.push(value as u8);
}

/// Appends `payload` prefixed by its canonical varint byte length to `out`.
pub fn write_framed_bytes(payload: &[u8], out: &mut Vec<u8>) -> Result<(), ProtocolError> {
    if payload.len() > MAX_MESSAGE {
        return Err(ProtocolError::OverMaxMessage {
            len: payload.len() as u64,
        });
    }
    encode_varint(payload.len() as u64, out);
    out.extend_from_slice(payload);
    Ok(())
}

/// Returns `payload` prefixed by its canonical varint byte length.
pub fn frame_bytes(payload: &[u8]) -> Result<Vec<u8>, ProtocolError> {
    let mut out = Vec::with_capacity(payload.len().saturating_add(5));
    write_framed_bytes(payload, &mut out)?;
    Ok(out)
}

/// Outcome of attempting to decode a canonical varint length prefix from a buffer.
enum VarintStep {
    NeedMore,
    Ready { value: u64, consumed: usize },
}

fn parse_canonical_varint(buf: &[u8]) -> Result<VarintStep, ProtocolError> {
    let mut value: u64 = 0;
    for (i, &byte) in buf.iter().enumerate() {
        if byte < 0x80 {
            // Multi-byte varint ending in 0x00 is non-canonical (overlong).
            if i > 0 && byte == 0 {
                return Err(ProtocolError::OverlongVarint);
            }
            value |= u64::from(byte) << (i * 7);
            return Ok(VarintStep::Ready {
                value,
                consumed: i + 1,
            });
        }
        if i + 1 >= MAX_VARINT_BYTES {
            // 5th byte still has the continuation bit set (>5-byte varint).
            return Err(ProtocolError::OverlongVarint);
        }
        value |= u64::from(byte & 0x7F) << (i * 7);
    }
    Ok(VarintStep::NeedMore)
}

/// Decodes one canonical varint-framed payload bounded by `max_message` from the front of
/// `input`, returning `(payload, remaining)`.
pub fn decode_framed_slice_bounded(
    input: &[u8],
    max_message: usize,
) -> Result<(&[u8], &[u8]), ProtocolError> {
    if input.is_empty() {
        return Err(ProtocolError::Truncated);
    }
    let (len, consumed) = match parse_canonical_varint(input)? {
        VarintStep::NeedMore => return Err(ProtocolError::Truncated),
        VarintStep::Ready { value, consumed } => (value, consumed),
    };
    if len > max_message as u64 {
        return Err(ProtocolError::OverMaxMessage { len });
    }
    let len_usize = len as usize;
    let body = &input[consumed..];
    if body.len() < len_usize {
        return Err(ProtocolError::Truncated);
    }
    Ok((&body[..len_usize], &body[len_usize..]))
}

/// Decodes one canonical varint-framed payload from the front of `input`, returning
/// `(payload, remaining)`.
pub fn decode_framed_slice(input: &[u8]) -> Result<(&[u8], &[u8]), ProtocolError> {
    decode_framed_slice_bounded(input, MAX_MESSAGE)
}

/// Decodes a single complete varint-framed payload covering all of `input`.
pub fn unframe_exact(input: &[u8]) -> Result<&[u8], ProtocolError> {
    unframe_exact_bounded(input, MAX_MESSAGE)
}

/// Decodes a single complete varint-framed payload bounded by `max_message` covering all of `input`.
pub fn unframe_exact_bounded(input: &[u8], max_message: usize) -> Result<&[u8], ProtocolError> {
    let (payload, rest) = decode_framed_slice_bounded(input, max_message)?;
    if !rest.is_empty() {
        return Err(ProtocolError::WireDecode(
            "trailing bytes after frame".into(),
        ));
    }
    Ok(payload)
}

/// Streaming incremental varint-length-prefixed framer for byte streams.
///
/// Rejects overlong (>5-byte or non-canonical) varints and lengths exceeding `max_message`
/// as soon as the header bytes arrive, without buffering or allocating based on untrusted
/// length prefixes. Uses a read cursor `head` to avoid per-frame `drain()` memmoves and
/// shrinks oversized backing buffers back to 64 KiB once drained.
#[derive(Debug)]
pub struct Framer {
    buf: Vec<u8>,
    head: usize,
    max_message: usize,
}

impl Default for Framer {
    fn default() -> Self {
        Self::new()
    }
}

impl Framer {
    pub fn new() -> Self {
        Self::with_max_message(MAX_MESSAGE)
    }

    pub fn with_max_message(max_message: usize) -> Self {
        Self {
            buf: Vec::new(),
            head: 0,
            max_message: max_message.min(MAX_MESSAGE),
        }
    }

    pub fn set_max_message(&mut self, max_message: usize) {
        self.max_message = max_message.min(MAX_MESSAGE);
    }

    /// Appends newly arrived bytes from the stream.
    pub fn push(&mut self, bytes: &[u8]) {
        if self.head >= self.buf.len() {
            self.reset_drained();
        } else if self.head > 0
            && (self.head >= FRAMER_SHRINK_CAP
                || self.buf.len().saturating_add(bytes.len()) > self.buf.capacity())
        {
            self.compact_unread();
        }
        self.buf.extend_from_slice(bytes);
    }

    /// Returns the next whole frame payload if buffered, `Ok(None)` if more bytes are
    /// needed, or a final [`ProtocolError`] if the stream violates framing rules.
    pub fn next_frame(&mut self) -> Result<Option<&[u8]>, ProtocolError> {
        self.next_frame_max(self.max_message)
    }

    /// Returns the next whole frame payload bounded by `max_message`.
    pub fn next_frame_max(&mut self, max_message: usize) -> Result<Option<&[u8]>, ProtocolError> {
        let cap = max_message.min(MAX_MESSAGE);
        if self.head >= self.buf.len() {
            self.reset_drained();
            return Ok(None);
        }
        let unread = &self.buf[self.head..];
        let (len, consumed) = match parse_canonical_varint(unread)? {
            VarintStep::NeedMore => return Ok(None),
            VarintStep::Ready { value, consumed } => (value, consumed),
        };
        if len > cap as u64 {
            return Err(ProtocolError::OverMaxMessage { len });
        }
        let start = self.head + consumed;
        let end = start + len as usize;
        if self.buf.len() < end {
            return Ok(None);
        }
        self.head = end;
        Ok(Some(&self.buf[start..end]))
    }

    /// Call on stream EOF: succeeds iff no partial frame bytes remain buffered.
    pub fn finish(&mut self) -> Result<(), ProtocolError> {
        if self.head >= self.buf.len() {
            self.reset_drained();
            Ok(())
        } else {
            Err(ProtocolError::Truncated)
        }
    }

    /// Whether no unread bytes remain buffered.
    pub fn is_empty(&self) -> bool {
        self.head >= self.buf.len()
    }

    /// Volatile-zeroes all consumed bytes (e.g. after reading a `LaneOpening` or `Down::Open`)
    /// while preserving any unread tail.
    pub fn scrub_consumed(&mut self) {
        if self.head == 0 {
            return;
        }
        let end = self.head.min(self.buf.len());
        Capability::scrub(&mut self.buf[..end]);
        if end >= self.buf.len() {
            self.reset_drained();
        } else {
            let rem = self.buf.len() - end;
            self.buf.copy_within(end.., 0);
            Capability::scrub(&mut self.buf[rem..]);
            self.buf.truncate(rem);
            self.head = 0;
        }
    }

    /// Volatile-zeroes the entire buffered contents and resets the framer.
    pub fn scrub(&mut self) {
        Capability::scrub(&mut self.buf);
        self.reset_drained();
    }

    #[cfg(test)]
    pub(crate) fn capacity(&self) -> usize {
        self.buf.capacity()
    }

    fn reset_drained(&mut self) {
        self.buf.clear();
        self.head = 0;
        if self.buf.capacity() > FRAMER_SHRINK_CAP {
            self.buf.shrink_to(FRAMER_SHRINK_CAP);
        }
    }

    fn compact_unread(&mut self) {
        let rem = self.buf.len() - self.head;
        self.buf.copy_within(self.head.., 0);
        self.buf.truncate(rem);
        self.head = 0;
    }
}

// ---------------------------------------------------------------------------
// Top-level message encode / decode trait and free functions.

/// A protobuf parser failure or a refusal during domain validation.
/// The original decoder is the compatibility boundary for the public refusal rules.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum MessageDecodeError {
    #[error("{0}")]
    Protocol(#[from] ProtocolError),
    #[error("{}", ProtocolError::UnknownField)]
    UnknownField(#[source] buffa::DecodeError),
    #[error("protobuf wire decode failed: {0}")]
    Wire(#[source] buffa::DecodeError),
}

impl From<MessageDecodeError> for ProtocolError {
    fn from(error: MessageDecodeError) -> Self {
        match error {
            MessageDecodeError::Protocol(reason) => reason,
            MessageDecodeError::UnknownField(_) => Self::UnknownField,
            MessageDecodeError::Wire(source) => Self::WireDecode(source.to_string()),
        }
    }
}

/// Common wire encoding/decoding interface for all 8 top-level `proto/skiff.proto` messages.
pub trait WireMessage: Sized {
    /// Encodes this message to raw protobuf bytes.
    fn encode(&self) -> Vec<u8>;

    /// Appends raw protobuf bytes of this message to `out`.
    fn encode_into(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.encode());
    }

    /// Encodes this message prefixed by its canonical varint length.
    fn encode_framed(&self) -> Result<Vec<u8>, ProtocolError> {
        frame_bytes(&self.encode())
    }

    /// Appends this message prefixed by its canonical varint length to `out`.
    fn encode_framed_into(&self, out: &mut Vec<u8>) -> Result<(), ProtocolError> {
        write_framed_bytes(&self.encode(), out)
    }

    /// Decodes and validates a raw protobuf payload strictly.
    fn decode(bytes: &[u8]) -> Result<Self, ProtocolError>;

    /// Preserves the native parser cause when this decoder provides one.
    fn decode_typed(bytes: &[u8]) -> Result<Self, MessageDecodeError> {
        Self::decode(bytes).map_err(MessageDecodeError::Protocol)
    }

    /// Decodes one varint-framed message from the front of `input`, returning `(msg, rest)`.
    fn decode_framed(input: &[u8]) -> Result<(Self, &[u8]), ProtocolError> {
        let (payload, rest) = decode_framed_slice(input)?;
        Ok((Self::decode(payload)?, rest))
    }
}

/// Appends any [`WireMessage`] with its canonical varint length prefix to `out`.
pub fn write_frame<M: WireMessage>(msg: &M, out: &mut Vec<u8>) -> Result<(), ProtocolError> {
    msg.encode_framed_into(out)
}

/// Reads one varint-framed [`WireMessage`] from `input`, returning `(msg, remaining)`.
pub fn read_frame<M: WireMessage>(input: &[u8]) -> Result<(M, &[u8]), ProtocolError> {
    M::decode_framed(input)
}

pub fn encode_opening(msg: &Opening) -> Vec<u8> {
    msg.encode()
}
pub fn decode_opening(bytes: &[u8]) -> Result<Opening, ProtocolError> {
    Opening::decode(bytes)
}

pub fn encode_answer(msg: &Answer) -> Vec<u8> {
    msg.encode()
}
pub fn decode_answer(bytes: &[u8]) -> Result<Answer, ProtocolError> {
    Answer::decode(bytes)
}

pub fn encode_down(msg: &Down) -> Vec<u8> {
    msg.encode()
}
pub fn decode_down(bytes: &[u8]) -> Result<Down, ProtocolError> {
    Down::decode(bytes)
}

pub fn encode_up(msg: &Up) -> Vec<u8> {
    msg.encode()
}
pub fn decode_up(bytes: &[u8]) -> Result<Up, ProtocolError> {
    Up::decode(bytes)
}

pub fn encode_lane_opening(msg: &LaneOpening) -> Vec<u8> {
    msg.encode()
}
pub fn decode_lane_opening(bytes: &[u8]) -> Result<LaneOpening, ProtocolError> {
    LaneOpening::decode(bytes)
}

pub fn encode_frame(msg: &Frame) -> Vec<u8> {
    msg.encode()
}
pub fn decode_frame(bytes: &[u8]) -> Result<Frame, ProtocolError> {
    Frame::decode(bytes)
}

pub fn encode_from_page(msg: &FromPage) -> Vec<u8> {
    msg.encode()
}
pub fn decode_from_page(bytes: &[u8]) -> Result<FromPage, ProtocolError> {
    FromPage::decode(bytes)
}

pub fn encode_to_page(msg: &ToPage) -> Vec<u8> {
    msg.encode()
}
pub fn decode_to_page(bytes: &[u8]) -> Result<ToPage, ProtocolError> {
    ToPage::decode(bytes)
}

#[cfg(test)]
#[test]
fn protocol_diagnostics_keep_the_wire_refusal_and_limits() {
    let err = decode_framed_slice(&[0x80, 0]).unwrap_err();
    assert_eq!(err, ProtocolError::OverlongVarint);
    assert_eq!(err.to_string(), "overlong or non-canonical varint");
    let err = decode_framed_slice_bounded(&[5], 4).unwrap_err();
    assert_eq!(err, ProtocolError::OverMaxMessage { len: 5 });
    assert_eq!(
        err.to_string(),
        format!("message length 5 exceeds max {MAX_MESSAGE}")
    );
    let total = MAX_SELECTION_BYTES + 1;
    assert_eq!(
        ProtocolError::SelectionTooLarge { total }.to_string(),
        format!("selection total {total} bytes exceeds {MAX_SELECTION_BYTES}")
    );
    assert_eq!(
        ProtocolError::MissingOneof("up.is").to_string(),
        "missing required oneof: up.is"
    );
}

#[cfg(test)]
#[test]
fn typed_decode_preserves_parser_cause_and_refusal_rules() {
    use std::error::Error;
    for (input, cause) in [
        (&[0x80][..], buffa::DecodeError::UnexpectedEof),
        (
            &[0xb8, 0x3e, 1][..],
            buffa::DecodeError::UnknownFieldLimitExceeded,
        ),
    ] {
        let typed = Opening::decode_typed(input).unwrap_err();
        let legacy = Opening::decode(input).unwrap_err();
        assert_eq!(
            typed.source().unwrap().downcast_ref::<buffa::DecodeError>(),
            Some(&cause)
        );
        assert_eq!(typed.to_string(), legacy.to_string());
        assert_eq!(ProtocolError::from(typed), legacy);
    }
    assert!(matches!(
        Opening::decode_typed(&[]),
        Err(MessageDecodeError::Protocol(ProtocolError::MissingOneof(_)))
    ));
}
