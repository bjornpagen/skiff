//! Strict representation-first protobuf boundary for `proto/skiff.proto`.
//!
//! Every message crossing a socket or WebSocket is decoded once here into domain types
//! whose invariants hold by construction: unknown fields (including unknown closed-enum
//! tags) are rejected recursively at every nesting level, and every `protovalidate` rule
//! plus boundary cap (16 MiB total `Selection` payload, non-empty `Link` host, canonical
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

/// Capability byte length (256 bits).
pub const CAPABILITY_LEN: usize = 32;

/// SHA-256 schema digest byte length.
pub const SCHEMA_DIGEST_LEN: usize = 32;

/// Why wire bytes or a domain constructor were refused at the protocol boundary.
///
/// Each variant corresponds 1-to-1 with `skiff.fixtures.RefusalRule`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProtocolError {
    /// Framed input ended before a complete length prefix or payload.
    Truncated,
    /// Framed length-prefix varint is non-canonical or exceeds 5 bytes.
    OverlongVarint,
    /// Message or framed length exceeds [`MAX_MESSAGE`] (64 MiB).
    OverMaxMessage { len: u64 },
    /// Raw protobuf wire decoding failed.
    WireDecode(String),
    /// An unknown field or unknown closed-enum value was present anywhere in the message.
    UnknownField,
    /// A required `oneof` was unset.
    MissingOneof(&'static str),
    /// A required field was unset.
    MissingRequired(&'static str),
    /// A numeric field fell outside its permitted range.
    OutOfRange(&'static str),
    /// A string, bytes, or repeated field fell outside its permitted length or count.
    InvalidLength(&'static str),
    /// A string field failed its required pattern (`Open.codec` or `Representation.mime`).
    InvalidPattern(&'static str),
    /// A repeated field with `unique = true` contained a duplicate item.
    DuplicateItem(&'static str),
    /// `CursorImage.bgra` length did not equal `width * height * 4`.
    CursorPixels,
    /// `CursorImage` hot spot fell outside `0..width` x `0..height`.
    CursorHot,
    /// `Selection` contained duplicate MIME types.
    SelectionUnique,
    /// Total byte length across `Selection.representations` exceeded 16 MiB.
    SelectionTooLarge { total: usize },
    /// `Representation` payload kind did not match `mime.starts_with("text/")`.
    RepresentationText,
    /// `Link.url` scheme was neither `http://` nor `https://`.
    LinkScheme,
    /// `Link.url` was not a valid RFC 3986 URI.
    LinkUri,
    /// `Link.url` had an empty host.
    LinkWithoutHost,
    /// `PointerFrame` carried no motion, no buttons, and no scroll.
    PointerEmpty,
    /// `PointerFrame.buttons` listed the same button more than once.
    PointerButtonsUnique,
    /// `ContinuousScroll` had `(0, 0)` delta without `Ended` or `Cancelled` phase.
    ContinuousScrollEmpty,
    /// `DiscreteScroll` had `(0, 0)` delta.
    DiscreteScrollEmpty,
    /// `TextCommit.text` contained a NUL (`\0`) byte.
    TextCommitNul,
    /// `TextDelete` deleted 0 units (`before == 0 && after == 0`).
    TextDeleteEmpty,
    /// `AudioPacket.samples` was not one of `[120, 240, 480, 960, 1920, 2880]`.
    AudioSamples(u32),
    /// `TabletMotion` carried no samples, no tip change, and no buttons.
    TabletMotionEmpty,
    /// `TabletMotion.buttons` listed the same tablet button more than once.
    TabletButtonsUnique,
}

impl std::fmt::Display for ProtocolError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ProtocolError::Truncated => write!(f, "framed message ended early"),
            ProtocolError::OverlongVarint => write!(f, "overlong or non-canonical varint"),
            ProtocolError::OverMaxMessage { len } => {
                write!(f, "message length {len} exceeds max {MAX_MESSAGE}")
            }
            ProtocolError::WireDecode(msg) => write!(f, "protobuf wire decode failed: {msg}"),
            ProtocolError::UnknownField => write!(f, "unknown field or closed enum value"),
            ProtocolError::MissingOneof(w) => write!(f, "missing required oneof: {w}"),
            ProtocolError::MissingRequired(w) => write!(f, "missing required field: {w}"),
            ProtocolError::OutOfRange(w) => write!(f, "value out of range: {w}"),
            ProtocolError::InvalidLength(w) => write!(f, "invalid length: {w}"),
            ProtocolError::InvalidPattern(w) => write!(f, "invalid pattern: {w}"),
            ProtocolError::DuplicateItem(w) => write!(f, "duplicate item in {w}"),
            ProtocolError::CursorPixels => write!(f, "cursor bgra does not match width*height*4"),
            ProtocolError::CursorHot => write!(f, "cursor hot spot is outside the image"),
            ProtocolError::SelectionUnique => write!(f, "duplicate MIME type in selection"),
            ProtocolError::SelectionTooLarge { total } => {
                write!(
                    f,
                    "selection total {total} bytes exceeds {MAX_SELECTION_BYTES}"
                )
            }
            ProtocolError::RepresentationText => {
                write!(
                    f,
                    "text/ MIME must carry UTF-8 text; other MIME must carry bytes"
                )
            }
            ProtocolError::LinkScheme => write!(f, "link scheme must be http:// or https://"),
            ProtocolError::LinkUri => write!(f, "link is not a valid RFC 3986 URI"),
            ProtocolError::LinkWithoutHost => write!(f, "link must have a non-empty host"),
            ProtocolError::PointerEmpty => write!(f, "pointer frame changes nothing"),
            ProtocolError::PointerButtonsUnique => write!(f, "duplicate button in pointer frame"),
            ProtocolError::ContinuousScrollEmpty => {
                write!(f, "non-terminal continuous scroll must move")
            }
            ProtocolError::DiscreteScrollEmpty => write!(f, "discrete scroll must move"),
            ProtocolError::TextCommitNul => write!(f, "committed text contains NUL"),
            ProtocolError::TextDeleteEmpty => write!(f, "text delete must delete at least 1 unit"),
            ProtocolError::AudioSamples(s) => write!(f, "unsupported 48 kHz Opus samples: {s}"),
            ProtocolError::TabletMotionEmpty => write!(f, "tablet motion changes nothing"),
            ProtocolError::TabletButtonsUnique => {
                write!(f, "duplicate button in tablet motion")
            }
        }
    }
}

impl std::error::Error for ProtocolError {}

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
