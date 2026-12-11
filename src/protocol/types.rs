//! Representation-first Rust domain types for every message in `proto/skiff.proto`.
//!
//! Every invariant enforced at the wire boundary holds by construction on these types.

use super::uri::validate_http_url;
use super::{
    ProtocolError, CAPABILITY_LEN, MAX_SELECTION_BYTES, MAX_SURFACE_ORIGIN_BYTES, SCHEMA_DIGEST,
    SCHEMA_DIGEST_LEN,
};
use crate::keys::KeyUsage;
use std::collections::HashSet;
use std::num::NonZeroU64;

// ---------------------------------------------------------------------------
// Branded & validated primitives.

/// A 256-bit session capability: constant-time equality, redacted `Debug`, zeroed on drop.
#[derive(Clone)]
pub struct Capability([u8; CAPABILITY_LEN]);

impl Capability {
    pub fn from_bytes(bytes: [u8; CAPABILITY_LEN]) -> Self {
        Self(bytes)
    }

    pub fn from_slice(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let arr: [u8; CAPABILITY_LEN] = bytes
            .try_into()
            .map_err(|_| ProtocolError::InvalidLength("capability"))?;
        Ok(Self(arr))
    }

    pub fn mint() -> Result<Self, getrandom::Error> {
        let mut bytes = [0u8; CAPABILITY_LEN];
        getrandom::fill(&mut bytes)?;
        Ok(Self(bytes))
    }

    pub fn as_bytes(&self) -> &[u8; CAPABILITY_LEN] {
        &self.0
    }

    /// Volatile-zeroes a slice holding secret capability material before drop or reuse.
    pub fn scrub(bytes: &mut [u8]) {
        for b in bytes {
            // SAFETY: `b` is a valid, aligned, exclusive reference into `bytes`.
            unsafe { std::ptr::write_volatile(b, 0) };
        }
        std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
    }
}

impl PartialEq for Capability {
    fn eq(&self, other: &Self) -> bool {
        let mut diff = 0u8;
        for (a, b) in self.0.iter().zip(other.0.iter()) {
            diff |= a ^ b;
        }
        std::hint::black_box(diff) == 0
    }
}

impl Eq for Capability {}

impl std::fmt::Debug for Capability {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Capability([REDACTED])")
    }
}

impl Drop for Capability {
    fn drop(&mut self) {
        Self::scrub(&mut self.0);
    }
}

/// SHA-256 digest of `proto/skiff.proto`, distinct from [`Capability`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SchemaDigest([u8; SCHEMA_DIGEST_LEN]);

impl SchemaDigest {
    /// The digest compiled into this binary.
    pub const CURRENT: Self = Self(SCHEMA_DIGEST);

    pub const fn new(bytes: [u8; SCHEMA_DIGEST_LEN]) -> Self {
        Self(bytes)
    }

    pub fn from_slice(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let arr: [u8; SCHEMA_DIGEST_LEN] = bytes
            .try_into()
            .map_err(|_| ProtocolError::InvalidLength("schema"))?;
        Ok(Self(arr))
    }

    pub const fn as_bytes(&self) -> &[u8; SCHEMA_DIGEST_LEN] {
        &self.0
    }

    pub fn is_current(&self) -> bool {
        *self == Self::CURRENT
    }
}

/// Validated WebCodecs AV1 codec string: `^av01\.[0-2]\.[0-9]{2}[MH]\.(08|10|12)$`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Codec(String);

impl Codec {
    pub fn parse(s: impl Into<String>) -> Result<Self, ProtocolError> {
        let s = s.into();
        if is_valid_av1_codec(&s) {
            Ok(Self(s))
        } else {
            Err(ProtocolError::InvalidPattern("open.codec"))
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn into_string(self) -> String {
        self.0
    }
}

fn is_valid_av1_codec(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() != 13 {
        return false;
    }
    &b[0..5] == b"av01."
        && matches!(b[5], b'0'..=b'2')
        && b[6] == b'.'
        && b[7].is_ascii_digit()
        && b[8].is_ascii_digit()
        && matches!(b[9], b'M' | b'H')
        && b[10] == b'.'
        && matches!(&b[11..13], b"08" | b"10" | b"12")
}

/// Validated `http://` or `https://` URL with a non-empty host (printable ASCII, `1..=8192` bytes).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Url(String);

impl Url {
    pub const MAX_LEN: usize = 8192;

    pub fn parse(s: impl Into<String>) -> Result<Self, ProtocolError> {
        let s = s.into();
        validate_http_url(&s)?;
        Ok(Self(s))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn into_string(self) -> String {
        self.0
    }
}

/// Validated human-readable surface origin label (`1..=128` UTF-8 bytes, no control characters).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct SurfaceOrigin(String);

impl SurfaceOrigin {
    pub const MAX_BYTES: usize = MAX_SURFACE_ORIGIN_BYTES;

    pub fn new(origin: impl Into<String>) -> Result<Self, ProtocolError> {
        let origin = origin.into();
        if origin.is_empty()
            || origin.len() > Self::MAX_BYTES
            || origin.chars().any(char::is_control)
        {
            return Err(ProtocolError::InvalidLength("surface_show.origin"));
        }
        Ok(Self(origin))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn into_string(self) -> String {
        self.0
    }
}

/// Request to show a URL in the viewer's native in-app web surface, optionally carrying a
/// non-zero routing handle (`target`) and a human-readable `origin` label.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SurfaceShow {
    url: Url,
    target: Option<NonZeroU64>,
    origin: Option<SurfaceOrigin>,
}

impl SurfaceShow {
    pub const MAX_ORIGIN_BYTES: usize = MAX_SURFACE_ORIGIN_BYTES;

    pub fn new(
        url: Url,
        target: Option<NonZeroU64>,
        origin: Option<String>,
    ) -> Result<Self, ProtocolError> {
        let origin = origin.map(SurfaceOrigin::new).transpose()?;
        Ok(Self {
            url,
            target,
            origin,
        })
    }

    pub fn url_only(url: Url) -> Self {
        Self {
            url,
            target: None,
            origin: None,
        }
    }

    pub fn url(&self) -> &Url {
        &self.url
    }

    pub fn into_url(self) -> Url {
        self.url
    }

    pub const fn target(&self) -> Option<NonZeroU64> {
        self.target
    }

    pub fn origin(&self) -> Option<&str> {
        self.origin.as_ref().map(SurfaceOrigin::as_str)
    }
}

/// Action targeting the viewer's native in-app web surface.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SurfaceAction {
    Show(SurfaceShow),
    Dismiss,
}

/// Web target sent by `skiff open`: system browser (`External`) or in-app web surface (`Surface`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OpenTarget {
    External(Url),
    Surface(SurfaceAction),
}

/// Diagnostic failure detail (`1..=1024` Unicode scalar values).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Failure(String);

impl Failure {
    pub const MAX_LEN: usize = 1024;

    pub fn new(detail: impl Into<String>) -> Result<Self, ProtocolError> {
        let detail = detail.into();
        let chars = detail.chars().count();
        if chars == 0 || chars > Self::MAX_LEN {
            return Err(ProtocolError::InvalidLength("detail"));
        }
        Ok(Self(detail))
    }

    pub fn detail(&self) -> &str {
        &self.0
    }

    pub fn into_string(self) -> String {
        self.0
    }
}

/// Non-empty JSON stats payload for [`Answer::StatsJson`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StatsJson(String);

impl StatsJson {
    pub fn new(json: impl Into<String>) -> Result<Self, ProtocolError> {
        let json = json.into();
        if json.is_empty() {
            return Err(ProtocolError::InvalidLength("answer.stats_json"));
        }
        Ok(Self(json))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn into_string(self) -> String {
        self.0
    }
}

/// Non-empty PNG screenshot bytes for [`Answer::Png`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Png(Vec<u8>);

impl Png {
    pub fn new(bytes: Vec<u8>) -> Result<Self, ProtocolError> {
        if bytes.is_empty() {
            return Err(ProtocolError::InvalidLength("answer.png"));
        }
        Ok(Self(bytes))
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }

    pub fn into_bytes(self) -> Vec<u8> {
        self.0
    }
}

/// Canonical bare lowercase `type/subtype` MIME type (`<= 255` chars, no parameters).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct MimeType(String);

impl MimeType {
    pub const MAX_LEN: usize = 255;

    pub fn parse(mime: impl Into<String>) -> Result<Self, ProtocolError> {
        let mime = mime.into();
        if mime.chars().count() > Self::MAX_LEN {
            return Err(ProtocolError::InvalidLength("representation.mime"));
        }
        if !is_valid_mime(&mime) {
            return Err(ProtocolError::InvalidPattern("representation.mime"));
        }
        Ok(Self(mime))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn is_text(&self) -> bool {
        self.0.starts_with("text/")
    }

    pub fn into_string(self) -> String {
        self.0
    }
}

fn is_mime_first(b: u8) -> bool {
    b.is_ascii_lowercase() || b.is_ascii_digit()
}

fn is_mime_rest(b: u8) -> bool {
    is_mime_first(b)
        || matches!(
            b,
            b'!' | b'#' | b'$' | b'&' | b'^' | b'_' | b'.' | b'+' | b'-'
        )
}

fn is_valid_mime(s: &str) -> bool {
    let Some((ty, sub)) = s.split_once('/') else {
        return false;
    };
    if sub.contains('/') {
        return false;
    }
    let valid_part = |part: &str| {
        let mut iter = part.bytes();
        let Some(first) = iter.next() else {
            return false;
        };
        is_mime_first(first) && iter.all(is_mime_rest)
    };
    valid_part(ty) && valid_part(sub)
}

// ---------------------------------------------------------------------------
// Local control socket: Opening & Answer.

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Opening {
    Join,
    Stats,
    Screenshot,
    Open(OpenTarget),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Told {
    Viewer,
    Nobody,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Answer {
    StatsJson(StatsJson),
    Png(Png),
    Told(Told),
    Failed(Failure),
}

// ---------------------------------------------------------------------------
// Control stream: Down (daemon -> viewer) and shared types.

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Down {
    Open(Open),
    LaneAttached,
    Cursor(Cursor),
    Selection(Selection),
    OpenTarget(OpenTarget),
    Ended(Ended),
    Audio(AudioPacket),
    AudioStatus(AudioStatus),
    MicStatus(AudioStatus),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Open {
    pub capability: Capability,
    pub codec: Codec,
    pub schema: SchemaDigest,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Cursor {
    Hidden,
    Image(CursorImage),
}

/// Premultiplied BGRA8 cursor image (`1..=512` each side) with in-bounds hot spot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CursorImage {
    width: u32,
    height: u32,
    hot_x: u32,
    hot_y: u32,
    bgra: Vec<u8>,
}

impl CursorImage {
    pub const MIN_SIDE: u32 = 1;
    pub const MAX_SIDE: u32 = 512;

    pub fn new(
        width: u32,
        height: u32,
        hot_x: u32,
        hot_y: u32,
        bgra: Vec<u8>,
    ) -> Result<Self, ProtocolError> {
        if !(Self::MIN_SIDE..=Self::MAX_SIDE).contains(&width) {
            return Err(ProtocolError::OutOfRange("cursor_image.width"));
        }
        if !(Self::MIN_SIDE..=Self::MAX_SIDE).contains(&height) {
            return Err(ProtocolError::OutOfRange("cursor_image.height"));
        }
        let expected_len = (width as usize) * (height as usize) * 4;
        if bgra.len() != expected_len {
            return Err(ProtocolError::CursorPixels);
        }
        if hot_x >= width || hot_y >= height {
            return Err(ProtocolError::CursorHot);
        }
        Ok(Self {
            width,
            height,
            hot_x,
            hot_y,
            bgra,
        })
    }

    pub const fn width(&self) -> u32 {
        self.width
    }
    pub const fn height(&self) -> u32 {
        self.height
    }
    pub const fn hot_x(&self) -> u32 {
        self.hot_x
    }
    pub const fn hot_y(&self) -> u32 {
        self.hot_y
    }
    pub fn bgra(&self) -> &[u8] {
        &self.bgra
    }
    pub fn into_bgra(self) -> Vec<u8> {
        self.bgra
    }
}

/// Payload carried by a [`Representation`]: UTF-8 text for `text/*`, raw bytes otherwise.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RepresentationPayload {
    Text(String),
    Bytes(Vec<u8>),
}

/// One MIME-typed clipboard representation with `mime.is_text() == matches!(payload, Text(_))`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Representation {
    mime: MimeType,
    payload: RepresentationPayload,
}

impl Representation {
    pub const MAX_BYTES: usize = MAX_SELECTION_BYTES;

    pub fn new(mime: MimeType, payload: RepresentationPayload) -> Result<Self, ProtocolError> {
        match &payload {
            RepresentationPayload::Text(s) => {
                if s.is_empty() || s.len() > Self::MAX_BYTES {
                    return Err(ProtocolError::InvalidLength("representation.text"));
                }
                if !mime.is_text() {
                    return Err(ProtocolError::RepresentationText);
                }
            }
            RepresentationPayload::Bytes(b) => {
                if b.is_empty() || b.len() > Self::MAX_BYTES {
                    return Err(ProtocolError::InvalidLength("representation.data"));
                }
                if mime.is_text() {
                    return Err(ProtocolError::RepresentationText);
                }
            }
        }
        Ok(Self { mime, payload })
    }

    pub fn text(mime: MimeType, text: impl Into<String>) -> Result<Self, ProtocolError> {
        Self::new(mime, RepresentationPayload::Text(text.into()))
    }

    pub fn bytes(mime: MimeType, data: Vec<u8>) -> Result<Self, ProtocolError> {
        Self::new(mime, RepresentationPayload::Bytes(data))
    }

    pub fn mime(&self) -> &MimeType {
        &self.mime
    }

    pub fn payload(&self) -> &RepresentationPayload {
        &self.payload
    }

    pub fn byte_len(&self) -> usize {
        match &self.payload {
            RepresentationPayload::Text(s) => s.len(),
            RepresentationPayload::Bytes(b) => b.len(),
        }
    }
}

/// Clipboard selection (`1..=32` unique MIME representations, total payload `<= 16 MiB`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Selection {
    representations: Vec<Representation>,
}

impl Selection {
    pub const MIN_ITEMS: usize = 1;
    pub const MAX_ITEMS: usize = 32;

    pub fn new(representations: Vec<Representation>) -> Result<Self, ProtocolError> {
        if !(Self::MIN_ITEMS..=Self::MAX_ITEMS).contains(&representations.len()) {
            return Err(ProtocolError::InvalidLength("selection.representations"));
        }
        let mut seen = HashSet::with_capacity(representations.len());
        let mut total = 0usize;
        for rep in &representations {
            if !seen.insert(rep.mime().as_str()) {
                return Err(ProtocolError::SelectionUnique);
            }
            total = total.saturating_add(rep.byte_len());
            if total > MAX_SELECTION_BYTES {
                return Err(ProtocolError::SelectionTooLarge { total });
            }
        }
        Ok(Self { representations })
    }

    pub fn representations(&self) -> &[Representation] {
        &self.representations
    }

    pub fn into_representations(self) -> Vec<Representation> {
        self.representations
    }

    pub fn total_bytes(&self) -> usize {
        self.representations
            .iter()
            .map(Representation::byte_len)
            .sum()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ended {
    Displaced,
    Refused(Failure),
}

// ---------------------------------------------------------------------------
// First-class Opus 48 kHz audio.

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AudioChannels {
    Mono,
    Stereo,
}

/// The 6 standard 48 kHz Opus frame durations (RFC 6716).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[repr(u32)]
pub enum AudioSamples {
    Ms2_5 = 120,
    Ms5 = 240,
    Ms10 = 480,
    Ms20 = 960,
    Ms40 = 1920,
    Ms60 = 2880,
}

impl AudioSamples {
    pub const ALL: [Self; 6] = [
        Self::Ms2_5,
        Self::Ms5,
        Self::Ms10,
        Self::Ms20,
        Self::Ms40,
        Self::Ms60,
    ];

    pub const fn from_u32(samples: u32) -> Result<Self, ProtocolError> {
        match samples {
            120 => Ok(Self::Ms2_5),
            240 => Ok(Self::Ms5),
            480 => Ok(Self::Ms10),
            960 => Ok(Self::Ms20),
            1920 => Ok(Self::Ms40),
            2880 => Ok(Self::Ms60),
            other => Err(ProtocolError::AudioSamples(other)),
        }
    }

    pub const fn as_u32(self) -> u32 {
        self as u32
    }
}

/// One 48 kHz Opus audio packet (`1..=4096` bytes).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioPacket {
    pts_us: u64,
    samples: AudioSamples,
    channels: AudioChannels,
    opus: Vec<u8>,
}

impl AudioPacket {
    pub const MAX_OPUS_BYTES: usize = 4096;

    pub fn new(
        pts_us: u64,
        samples: AudioSamples,
        channels: AudioChannels,
        opus: Vec<u8>,
    ) -> Result<Self, ProtocolError> {
        if opus.is_empty() || opus.len() > Self::MAX_OPUS_BYTES {
            return Err(ProtocolError::InvalidLength("audio_packet.opus"));
        }
        Ok(Self {
            pts_us,
            samples,
            channels,
            opus,
        })
    }

    pub const fn pts_us(&self) -> u64 {
        self.pts_us
    }
    pub const fn samples(&self) -> AudioSamples {
        self.samples
    }
    pub const fn channels(&self) -> AudioChannels {
        self.channels
    }
    pub fn opus(&self) -> &[u8] {
        &self.opus
    }
    pub fn into_opus(self) -> Vec<u8> {
        self.opus
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StreamWish {
    Off,
    On,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AudioStatus {
    Off,
    Active,
    Unavailable(Failure),
}

// ---------------------------------------------------------------------------
// Control stream: Up (viewer -> daemon).

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Up {
    Pointer(PointerEvent),
    KeyboardEnter(KeyboardEnter),
    Key(Key),
    Leave,
    TextCommit(TextCommit),
    TextDelete(TextDelete),
    Selection(Selection),
    Display(DisplayWish),
    Watch(WatchState),
    Took(u32),
    Audio(StreamWish),
    Mic(StreamWish),
    MicPacket(AudioPacket),
    Tablet(TabletFrame),
    Deliver(Deliver),
}

/// Payload carried by a [`Deliver`] handoff: UTF-8 text or raw PNG bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeliverPayload {
    Text(String),
    Png(Vec<u8>),
}

/// Atomic content handoff from the viewer directly into a desktop window
/// (`1..=16 MiB`; text payloads disallow NUL bytes). When `target` is present, routes to the
/// daemon-issued window reply token from [`SurfaceShow::target`]; when absent, delivers to
/// the currently focused window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Deliver {
    payload: DeliverPayload,
    submit: bool,
    target: Option<NonZeroU64>,
}

impl Deliver {
    pub const MAX_BYTES: usize = MAX_SELECTION_BYTES;

    pub fn text(text: impl Into<String>, submit: bool) -> Result<Self, ProtocolError> {
        let text = text.into();
        if text.is_empty() || text.len() > Self::MAX_BYTES {
            return Err(ProtocolError::InvalidLength("deliver.text"));
        }
        if text.contains('\0') {
            return Err(ProtocolError::DeliverTextNul);
        }
        Ok(Self {
            payload: DeliverPayload::Text(text),
            submit,
            target: None,
        })
    }

    pub fn png(png: Vec<u8>, submit: bool) -> Result<Self, ProtocolError> {
        if png.is_empty() || png.len() > Self::MAX_BYTES {
            return Err(ProtocolError::InvalidLength("deliver.png"));
        }
        Ok(Self {
            payload: DeliverPayload::Png(png),
            submit,
            target: None,
        })
    }

    pub const fn with_target(mut self, target: Option<NonZeroU64>) -> Self {
        self.target = target;
        self
    }

    pub fn payload(&self) -> &DeliverPayload {
        &self.payload
    }

    pub const fn submit(&self) -> bool {
        self.submit
    }

    pub const fn target(&self) -> Option<NonZeroU64> {
        self.target
    }

    pub const fn is_text(&self) -> bool {
        matches!(self.payload, DeliverPayload::Text(_))
    }

    pub fn byte_len(&self) -> usize {
        match &self.payload {
            DeliverPayload::Text(s) => s.len(),
            DeliverPayload::Png(b) => b.len(),
        }
    }

    /// Converts this delivery payload into a single-representation clipboard [`Selection`]
    /// (`"text/plain"` or `"image/png"`).
    pub fn into_selection(self) -> Selection {
        let rep = match self.payload {
            DeliverPayload::Text(s) => {
                Representation::text(MimeType::parse("text/plain").expect("valid static MIME"), s)
                    .expect("validated Deliver text fits Selection")
            }
            DeliverPayload::Png(b) => {
                Representation::bytes(MimeType::parse("image/png").expect("valid static MIME"), b)
                    .expect("validated Deliver png fits Selection")
            }
        };
        Selection::new(vec![rep]).expect("single validated representation forms Selection")
    }

    /// Clones this delivery payload into a single-representation clipboard [`Selection`]
    /// (`"text/plain"` or `"image/png"`).
    pub fn to_selection(&self) -> Selection {
        self.clone().into_selection()
    }
}

// ---------------------------------------------------------------------------
// Stylus / graphics tablet input (Apple Pencil Pro, Wacom, pen PointerEvent).

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum TabletTool {
    Pen = 0,
    Eraser = 1,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum TabletButton {
    Stylus = 0,
    Stylus2 = 1,
    Stylus3 = 2,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TabletGesture {
    DoubleTap,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TabletButtonChange {
    pub button: TabletButton,
    pub state: ButtonState,
}

const MIN_TABLET_TILT_256: i16 = -23_040;
const MAX_TABLET_TILT_256: i16 = 23_040;
const MAX_TABLET_ROTATION_256: u32 = 92_159;
const MAX_TABLET_DT_US: u32 = 100_000;

#[derive(Clone, Copy)]
enum PoseKind {
    Hover,
    Contact,
}

fn validate_tablet_pose_axes(
    tilt_x_256: i16,
    tilt_y_256: i16,
    rotation_256: u32,
    dt_us: u32,
    kind: PoseKind,
) -> Result<(), ProtocolError> {
    if !(MIN_TABLET_TILT_256..=MAX_TABLET_TILT_256).contains(&tilt_x_256) {
        return Err(ProtocolError::OutOfRange(match kind {
            PoseKind::Hover => "hover_pose.tilt_x_256",
            PoseKind::Contact => "contact_pose.tilt_x_256",
        }));
    }
    if !(MIN_TABLET_TILT_256..=MAX_TABLET_TILT_256).contains(&tilt_y_256) {
        return Err(ProtocolError::OutOfRange(match kind {
            PoseKind::Hover => "hover_pose.tilt_y_256",
            PoseKind::Contact => "contact_pose.tilt_y_256",
        }));
    }
    if rotation_256 > MAX_TABLET_ROTATION_256 {
        return Err(ProtocolError::OutOfRange(match kind {
            PoseKind::Hover => "hover_pose.rotation_256",
            PoseKind::Contact => "contact_pose.rotation_256",
        }));
    }
    if dt_us > MAX_TABLET_DT_US {
        return Err(ProtocolError::OutOfRange(match kind {
            PoseKind::Hover => "hover_pose.dt_us",
            PoseKind::Contact => "contact_pose.dt_us",
        }));
    }
    Ok(())
}

/// Stylus hover telemetry pose (pressure is structurally absent).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct HoverPose {
    at: Point,
    distance: u16,
    tilt_x_256: i16,
    tilt_y_256: i16,
    rotation_256: u32,
    dt_us: u32,
}

impl HoverPose {
    pub const MAX_DISTANCE: u16 = 65_535;
    pub const MIN_TILT_256: i16 = MIN_TABLET_TILT_256;
    pub const MAX_TILT_256: i16 = MAX_TABLET_TILT_256;
    pub const MAX_ROTATION_256: u32 = MAX_TABLET_ROTATION_256;
    pub const MAX_DT_US: u32 = MAX_TABLET_DT_US;

    pub fn new(
        at: Point,
        distance: u16,
        tilt_x_256: i16,
        tilt_y_256: i16,
        rotation_256: u32,
        dt_us: u32,
    ) -> Result<Self, ProtocolError> {
        validate_tablet_pose_axes(tilt_x_256, tilt_y_256, rotation_256, dt_us, PoseKind::Hover)?;
        Ok(Self {
            at,
            distance,
            tilt_x_256,
            tilt_y_256,
            rotation_256,
            dt_us,
        })
    }

    pub const fn at(&self) -> Point {
        self.at
    }
    pub const fn distance(&self) -> u16 {
        self.distance
    }
    pub const fn tilt_x_256(&self) -> i16 {
        self.tilt_x_256
    }
    pub const fn tilt_y_256(&self) -> i16 {
        self.tilt_y_256
    }
    pub const fn rotation_256(&self) -> u32 {
        self.rotation_256
    }
    pub const fn dt_us(&self) -> u32 {
        self.dt_us
    }
}

/// Stylus surface-contact telemetry pose (hover distance is structurally absent).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ContactPose {
    at: Point,
    pressure: u16,
    tilt_x_256: i16,
    tilt_y_256: i16,
    rotation_256: u32,
    dt_us: u32,
}

impl ContactPose {
    pub const MAX_PRESSURE: u16 = 65_535;
    pub const MIN_TILT_256: i16 = MIN_TABLET_TILT_256;
    pub const MAX_TILT_256: i16 = MAX_TABLET_TILT_256;
    pub const MAX_ROTATION_256: u32 = MAX_TABLET_ROTATION_256;
    pub const MAX_DT_US: u32 = MAX_TABLET_DT_US;

    pub fn new(
        at: Point,
        pressure: u16,
        tilt_x_256: i16,
        tilt_y_256: i16,
        rotation_256: u32,
        dt_us: u32,
    ) -> Result<Self, ProtocolError> {
        validate_tablet_pose_axes(
            tilt_x_256,
            tilt_y_256,
            rotation_256,
            dt_us,
            PoseKind::Contact,
        )?;
        Ok(Self {
            at,
            pressure,
            tilt_x_256,
            tilt_y_256,
            rotation_256,
            dt_us,
        })
    }

    pub const fn at(&self) -> Point {
        self.at
    }
    pub const fn pressure(&self) -> u16 {
        self.pressure
    }
    pub const fn tilt_x_256(&self) -> i16 {
        self.tilt_x_256
    }
    pub const fn tilt_y_256(&self) -> i16 {
        self.tilt_y_256
    }
    pub const fn rotation_256(&self) -> u32 {
        self.rotation_256
    }
    pub const fn dt_us(&self) -> u32 {
        self.dt_us
    }
}

/// One stylus telemetry pose: either hovering above the surface or touching it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TabletPose {
    Hover(HoverPose),
    Contact(ContactPose),
}

impl TabletPose {
    pub const fn at(&self) -> Point {
        match self {
            TabletPose::Hover(h) => h.at(),
            TabletPose::Contact(c) => c.at(),
        }
    }

    pub const fn is_contact(&self) -> bool {
        match self {
            TabletPose::Hover(_) => false,
            TabletPose::Contact(_) => true,
        }
    }

    pub const fn pressure(&self) -> u16 {
        match self {
            TabletPose::Hover(_) => 0,
            TabletPose::Contact(c) => c.pressure(),
        }
    }

    pub const fn distance(&self) -> u16 {
        match self {
            TabletPose::Hover(h) => h.distance(),
            TabletPose::Contact(_) => 0,
        }
    }

    pub const fn tilt_x_256(&self) -> i16 {
        match self {
            TabletPose::Hover(h) => h.tilt_x_256(),
            TabletPose::Contact(c) => c.tilt_x_256(),
        }
    }

    pub const fn tilt_y_256(&self) -> i16 {
        match self {
            TabletPose::Hover(h) => h.tilt_y_256(),
            TabletPose::Contact(c) => c.tilt_y_256(),
        }
    }

    pub const fn rotation_256(&self) -> u32 {
        match self {
            TabletPose::Hover(h) => h.rotation_256(),
            TabletPose::Contact(c) => c.rotation_256(),
        }
    }

    pub const fn dt_us(&self) -> u32 {
        match self {
            TabletPose::Hover(h) => h.dt_us(),
            TabletPose::Contact(c) => c.dt_us(),
        }
    }
}

/// Stylus entered digitizer proximity with its initial hover or contact pose.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TabletProximityIn {
    pub tool: TabletTool,
    pub pose: TabletPose,
}

fn validate_tablet_buttons(
    buttons: &[TabletButtonChange],
    min: usize,
    field: &'static str,
) -> Result<(), ProtocolError> {
    if !(min..=TabletPoses::MAX_BUTTONS).contains(&buttons.len()) {
        return Err(ProtocolError::InvalidLength(field));
    }
    let mut seen = 0u8;
    for change in buttons {
        let bit = 1u8 << (change.button as u8);
        if seen & bit != 0 {
            return Err(ProtocolError::TabletButtonsUnique);
        }
        seen |= bit;
    }
    Ok(())
}

/// Non-empty batch of `1..=64` stylus poses with `0..=3` unique barrel button changes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TabletPoses {
    poses: Vec<TabletPose>,
    buttons: Vec<TabletButtonChange>,
}

impl TabletPoses {
    pub const MIN_POSES: usize = 1;
    pub const MAX_POSES: usize = 64;
    pub const MAX_BUTTONS: usize = 3;

    pub fn new(
        poses: Vec<TabletPose>,
        buttons: Vec<TabletButtonChange>,
    ) -> Result<Self, ProtocolError> {
        if !(Self::MIN_POSES..=Self::MAX_POSES).contains(&poses.len()) {
            return Err(ProtocolError::InvalidLength("tablet_poses.poses"));
        }
        validate_tablet_buttons(&buttons, 0, "tablet_poses.buttons")?;
        Ok(Self { poses, buttons })
    }

    pub fn poses(&self) -> &[TabletPose] {
        &self.poses
    }

    pub fn buttons(&self) -> &[TabletButtonChange] {
        &self.buttons
    }
}

/// Non-empty batch of `1..=3` unique barrel button changes without poses.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TabletButtons {
    buttons: Vec<TabletButtonChange>,
}

impl TabletButtons {
    pub const MIN_BUTTONS: usize = 1;
    pub const MAX_BUTTONS: usize = 3;

    pub fn new(buttons: Vec<TabletButtonChange>) -> Result<Self, ProtocolError> {
        validate_tablet_buttons(&buttons, Self::MIN_BUTTONS, "tablet_buttons.buttons")?;
        Ok(Self { buttons })
    }

    pub fn buttons(&self) -> &[TabletButtonChange] {
        &self.buttons
    }
}

/// Non-empty in-proximity tablet update: poses (plus optional buttons) or buttons only.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TabletUpdate {
    Poses(TabletPoses),
    Buttons(TabletButtons),
}

impl TabletUpdate {
    pub fn poses(&self) -> &[TabletPose] {
        match self {
            TabletUpdate::Poses(p) => p.poses(),
            TabletUpdate::Buttons(_) => &[],
        }
    }

    pub fn buttons(&self) -> &[TabletButtonChange] {
        match self {
            TabletUpdate::Poses(p) => p.buttons(),
            TabletUpdate::Buttons(b) => b.buttons(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TabletFrame {
    ProximityIn(TabletProximityIn),
    Update(TabletUpdate),
    ProximityOut,
    Gesture(TabletGesture),
}

/// Position in 1/256ths of a picture pixel (`0..=16_777_216`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Point {
    x: u32,
    y: u32,
}

impl Point {
    pub const MAX: u32 = 16_777_216;

    pub fn new(x: u32, y: u32) -> Result<Self, ProtocolError> {
        if x > Self::MAX {
            return Err(ProtocolError::OutOfRange("point.x"));
        }
        if y > Self::MAX {
            return Err(ProtocolError::OutOfRange("point.y"));
        }
        Ok(Self { x, y })
    }

    pub const fn x(self) -> u32 {
        self.x
    }
    pub const fn y(self) -> u32 {
        self.y
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Button {
    Primary,
    Secondary,
    Tertiary,
    Back,
    Forward,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ButtonState {
    Released,
    Pressed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ButtonChange {
    pub button: Button,
    pub state: ButtonState,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ScrollMovePhase {
    Began,
    Changed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ScrollStop {
    Ended,
    Cancelled,
}

/// Non-zero continuous scroll delta in 1/256ths of a picture pixel (`-16_777_216..=16_777_216`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ScrollMove {
    dx: i32,
    dy: i32,
    phase: Option<ScrollMovePhase>,
}

impl ScrollMove {
    pub const MIN: i32 = -16_777_216;
    pub const MAX: i32 = 16_777_216;

    pub fn new(dx: i32, dy: i32, phase: Option<ScrollMovePhase>) -> Result<Self, ProtocolError> {
        if !(Self::MIN..=Self::MAX).contains(&dx) {
            return Err(ProtocolError::OutOfRange("scroll_move.dx"));
        }
        if !(Self::MIN..=Self::MAX).contains(&dy) {
            return Err(ProtocolError::OutOfRange("scroll_move.dy"));
        }
        if dx == 0 && dy == 0 {
            return Err(ProtocolError::ScrollMoveEmpty);
        }
        Ok(Self { dx, dy, phase })
    }

    pub const fn dx(&self) -> i32 {
        self.dx
    }
    pub const fn dy(&self) -> i32 {
        self.dy
    }
    pub const fn phase(&self) -> Option<ScrollMovePhase> {
        self.phase
    }
}

/// Continuous pixel-surface scroll: either a non-zero movement or a zero-delta gesture stop.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ContinuousScroll {
    Move(ScrollMove),
    Stop(ScrollStop),
}

/// Discrete mouse-wheel scroll in 1/120th detent units (`-120_000..=120_000`, non-zero).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DiscreteScroll {
    dx_120: i32,
    dy_120: i32,
}

impl DiscreteScroll {
    pub const MIN: i32 = -120_000;
    pub const MAX: i32 = 120_000;

    pub fn new(dx_120: i32, dy_120: i32) -> Result<Self, ProtocolError> {
        if !(Self::MIN..=Self::MAX).contains(&dx_120) {
            return Err(ProtocolError::OutOfRange("discrete_scroll.dx_120"));
        }
        if !(Self::MIN..=Self::MAX).contains(&dy_120) {
            return Err(ProtocolError::OutOfRange("discrete_scroll.dy_120"));
        }
        if dx_120 == 0 && dy_120 == 0 {
            return Err(ProtocolError::DiscreteScrollEmpty);
        }
        Ok(Self { dx_120, dy_120 })
    }

    pub const fn dx_120(&self) -> i32 {
        self.dx_120
    }
    pub const fn dy_120(&self) -> i32 {
        self.dy_120
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Scroll {
    Continuous(ContinuousScroll),
    Discrete(DiscreteScroll),
}

fn validate_pointer_buttons(
    buttons: &[ButtonChange],
    min: usize,
    field: &'static str,
) -> Result<(), ProtocolError> {
    if !(min..=PointerMove::MAX_BUTTONS).contains(&buttons.len()) {
        return Err(ProtocolError::InvalidLength(field));
    }
    let mut seen = 0u8;
    for change in buttons {
        let bit = 1u8 << (change.button as u8);
        if seen & bit != 0 {
            return Err(ProtocolError::PointerButtonsUnique);
        }
        seen |= bit;
    }
    Ok(())
}

/// Pointer motion with `0..=5` unique button changes and an optional scroll.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PointerMove {
    at: Point,
    buttons: Vec<ButtonChange>,
    scroll: Option<Scroll>,
}

impl PointerMove {
    pub const MAX_BUTTONS: usize = 5;

    pub fn new(
        at: Point,
        buttons: Vec<ButtonChange>,
        scroll: Option<Scroll>,
    ) -> Result<Self, ProtocolError> {
        validate_pointer_buttons(&buttons, 0, "pointer_move.buttons")?;
        Ok(Self {
            at,
            buttons,
            scroll,
        })
    }

    pub const fn at(&self) -> Point {
        self.at
    }
    pub fn buttons(&self) -> &[ButtonChange] {
        &self.buttons
    }
    pub fn scroll(&self) -> Option<&Scroll> {
        self.scroll.as_ref()
    }
}

/// Non-empty `1..=5` unique button changes with an optional scroll (no motion).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PointerButtons {
    buttons: Vec<ButtonChange>,
    scroll: Option<Scroll>,
}

impl PointerButtons {
    pub const MIN_BUTTONS: usize = 1;
    pub const MAX_BUTTONS: usize = 5;

    pub fn new(buttons: Vec<ButtonChange>, scroll: Option<Scroll>) -> Result<Self, ProtocolError> {
        validate_pointer_buttons(&buttons, Self::MIN_BUTTONS, "pointer_buttons.buttons")?;
        Ok(Self { buttons, scroll })
    }

    pub fn buttons(&self) -> &[ButtonChange] {
        &self.buttons
    }
    pub fn scroll(&self) -> Option<&Scroll> {
        self.scroll.as_ref()
    }
}

/// Non-empty atomic pointer event (`wl_pointer.frame`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PointerEvent {
    Move(PointerMove),
    Buttons(PointerButtons),
    Scroll(Scroll),
}

impl PointerEvent {
    pub const fn at(&self) -> Option<Point> {
        match self {
            PointerEvent::Move(m) => Some(m.at()),
            PointerEvent::Buttons(_) | PointerEvent::Scroll(_) => None,
        }
    }

    pub fn buttons(&self) -> &[ButtonChange] {
        match self {
            PointerEvent::Move(m) => m.buttons(),
            PointerEvent::Buttons(b) => b.buttons(),
            PointerEvent::Scroll(_) => &[],
        }
    }

    pub fn scroll(&self) -> Option<&Scroll> {
        match self {
            PointerEvent::Move(m) => m.scroll(),
            PointerEvent::Buttons(b) => b.scroll(),
            PointerEvent::Scroll(s) => Some(s),
        }
    }

    pub fn is_pure_motion(&self) -> bool {
        match self {
            PointerEvent::Move(m) => m.buttons().is_empty() && m.scroll().is_none(),
            PointerEvent::Buttons(_) | PointerEvent::Scroll(_) => false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Lock {
    Caps,
    Num,
}

/// Keyboard focus arrival: unique pressed keys (`<= 16`) and unique active locks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyboardEnter {
    pressed: Vec<KeyUsage>,
    locked: Vec<Lock>,
}

impl KeyboardEnter {
    pub const MAX_PRESSED: usize = 16;

    pub fn new(pressed: Vec<KeyUsage>, locked: Vec<Lock>) -> Result<Self, ProtocolError> {
        if pressed.len() > Self::MAX_PRESSED {
            return Err(ProtocolError::InvalidLength("keyboard_enter.pressed"));
        }
        let mut seen_keys = [0u64; 4];
        for &k in &pressed {
            let hid = k.hid() as usize;
            let word = &mut seen_keys[hid >> 6];
            let bit = 1u64 << (hid & 63);
            if *word & bit != 0 {
                return Err(ProtocolError::DuplicateItem("keyboard_enter.pressed"));
            }
            *word |= bit;
        }
        let mut seen_locks = 0u8;
        for &l in &locked {
            let bit = 1u8 << (l as u8);
            if seen_locks & bit != 0 {
                return Err(ProtocolError::DuplicateItem("keyboard_enter.locked"));
            }
            seen_locks |= bit;
        }
        Ok(Self { pressed, locked })
    }

    pub fn pressed(&self) -> &[KeyUsage] {
        &self.pressed
    }
    pub fn locked(&self) -> &[Lock] {
        &self.locked
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum KeyState {
    Released,
    Pressed,
    Repeated,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Key {
    pub usage: KeyUsage,
    pub state: KeyState,
}

/// Settled UTF-8 text (`1..=4096` bytes, no NUL).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextCommit(String);

impl TextCommit {
    pub const MAX_BYTES: usize = 4096;

    pub fn new(text: impl Into<String>) -> Result<Self, ProtocolError> {
        let text = text.into();
        if text.is_empty() || text.len() > Self::MAX_BYTES {
            return Err(ProtocolError::InvalidLength("text_commit.text"));
        }
        if text.contains('\0') {
            return Err(ProtocolError::TextCommitNul);
        }
        Ok(Self(text))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn into_string(self) -> String {
        self.0
    }
}

/// Non-empty editing deletion around the insertion point (each count in `1..=1024`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TextDelete {
    Before(u32),
    After(u32),
    Both { before: u32, after: u32 },
}

impl TextDelete {
    pub const MIN_SIDE: u32 = 1;
    pub const MAX_SIDE: u32 = 1024;

    pub fn before(count: u32) -> Result<Self, ProtocolError> {
        if !(Self::MIN_SIDE..=Self::MAX_SIDE).contains(&count) {
            return Err(ProtocolError::OutOfRange("text_delete.before"));
        }
        Ok(Self::Before(count))
    }

    pub fn after(count: u32) -> Result<Self, ProtocolError> {
        if !(Self::MIN_SIDE..=Self::MAX_SIDE).contains(&count) {
            return Err(ProtocolError::OutOfRange("text_delete.after"));
        }
        Ok(Self::After(count))
    }

    pub fn both(before: u32, after: u32) -> Result<Self, ProtocolError> {
        if !(Self::MIN_SIDE..=Self::MAX_SIDE).contains(&before) {
            return Err(ProtocolError::OutOfRange("text_delete_range.before"));
        }
        if !(Self::MIN_SIDE..=Self::MAX_SIDE).contains(&after) {
            return Err(ProtocolError::OutOfRange("text_delete_range.after"));
        }
        Ok(Self::Both { before, after })
    }

    pub fn new(before: u32, after: u32) -> Result<Self, ProtocolError> {
        match (before, after) {
            (0, 0) => Err(ProtocolError::OutOfRange("text_delete")),
            (b, 0) => Self::before(b),
            (0, a) => Self::after(a),
            (b, a) => Self::both(b, a),
        }
    }

    pub const fn before_count(&self) -> u32 {
        match self {
            TextDelete::Before(b) | TextDelete::Both { before: b, .. } => *b,
            TextDelete::After(_) => 0,
        }
    }

    pub const fn after_count(&self) -> u32 {
        match self {
            TextDelete::After(a) | TextDelete::Both { after: a, .. } => *a,
            TextDelete::Before(_) => 0,
        }
    }
}

/// Desired display geometry (`1..=16384` px each side, `30..=1200` scale in 1/120ths).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DisplayWish {
    width: u32,
    height: u32,
    scale_120: u32,
}

impl DisplayWish {
    pub const MIN_SIDE: u32 = 1;
    pub const MAX_SIDE: u32 = 16_384;
    pub const MIN_SCALE_120: u32 = 30;
    pub const MAX_SCALE_120: u32 = 1_200;

    pub fn new(width: u32, height: u32, scale_120: u32) -> Result<Self, ProtocolError> {
        if !(Self::MIN_SIDE..=Self::MAX_SIDE).contains(&width) {
            return Err(ProtocolError::OutOfRange("display_wish.width"));
        }
        if !(Self::MIN_SIDE..=Self::MAX_SIDE).contains(&height) {
            return Err(ProtocolError::OutOfRange("display_wish.height"));
        }
        if !(Self::MIN_SCALE_120..=Self::MAX_SCALE_120).contains(&scale_120) {
            return Err(ProtocolError::OutOfRange("display_wish.scale_120"));
        }
        Ok(Self {
            width,
            height,
            scale_120,
        })
    }

    pub const fn width(self) -> u32 {
        self.width
    }
    pub const fn height(self) -> u32 {
        self.height
    }
    pub const fn scale_120(self) -> u32 {
        self.scale_120
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Holds {
    Nothing,
    Through(u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WatchState {
    Off,
    Watching(Holds),
}

// ---------------------------------------------------------------------------
// Lane & Page WebSocket messages.

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LaneOpening {
    pub capability: Capability,
    pub holds: Holds,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Coding {
    Key,
    Delta,
}

/// One encoded AV1 video frame with non-empty temporal unit bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    version: u32,
    coding: Coding,
    pipe_us: u32,
    av1: Vec<u8>,
}

impl Frame {
    pub fn new(
        version: u32,
        coding: Coding,
        pipe_us: u32,
        av1: Vec<u8>,
    ) -> Result<Self, ProtocolError> {
        if av1.is_empty() {
            return Err(ProtocolError::InvalidLength("frame.av1"));
        }
        Ok(Self {
            version,
            coding,
            pipe_us,
            av1,
        })
    }

    pub const fn version(&self) -> u32 {
        self.version
    }
    pub const fn coding(&self) -> Coding {
        self.coding
    }
    pub const fn pipe_us(&self) -> u32 {
        self.pipe_us
    }
    pub fn av1(&self) -> &[u8] {
        &self.av1
    }
    pub fn into_av1(self) -> Vec<u8> {
        self.av1
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FromPage {
    Up(Up),
    OpenLane(LaneOpening),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RelayEnded {
    NoDoor,
    Ssh(Failure),
    ControlEnded(Failure),
    LaneRefused(Failure),
    Malformed(Failure),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ToPage {
    Down(Down),
    Frame(Frame),
    LaneEnded,
    Ended(RelayEnded),
}
