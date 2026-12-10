import Foundation

/// Why wire bytes or a domain constructor were refused at the protocol boundary.
///
/// Each case corresponds 1-to-1 with `skiff.fixtures.RefusalRule`.
public enum ProtocolError: Error, Equatable, Hashable, Sendable, CustomStringConvertible {
    /// Framed input ended before a complete length prefix or payload.
    case truncated
    /// Framed length-prefix varint is non-canonical or exceeds 10 bytes / `UInt64`.
    case overlongVarint
    /// Message or framed length exceeds `maxMessage` (64 MiB).
    case overMaxMessage(length: UInt64)
    /// Raw protobuf wire decoding failed.
    case wireDecode(String)
    /// An unknown field or unknown closed-enum value was present anywhere in the message.
    case unknownField
    /// A required `oneof` was unset.
    case missingOneof(String)
    /// A required field was unset.
    case missingRequired(String)
    /// A numeric field fell outside its permitted range.
    case outOfRange(String)
    /// A string, bytes, or repeated field fell outside its permitted length or count.
    case invalidLength(String)
    /// A string field failed its required pattern (`Open.codec` or `Representation.mime`).
    case invalidPattern(String)
    /// A repeated field with `unique = true` contained a duplicate item.
    case duplicateItem(String)
    /// `CursorImage.bgra` length did not equal `width * height * 4`.
    case cursorPixels
    /// `CursorImage` hot spot fell outside `0..<width` x `0..<height`.
    case cursorHot
    /// `Selection` contained duplicate MIME types.
    case selectionUnique
    /// Total byte length across `Selection.representations` exceeded 16 MiB.
    case selectionTooLarge(total: Int)
    /// `Representation` payload kind did not match `mime.isText`.
    case representationText
    /// `Link.url` scheme was neither `http://` nor `https://`.
    case linkScheme
    /// `Link.url` was not a valid RFC 3986 URI.
    case linkURI
    /// `Link.url` had an empty host.
    case linkWithoutHost
    /// `PointerFrame` carried no motion, no buttons, and no scroll.
    case pointerEmpty
    /// `PointerFrame.buttons` listed the same button more than once.
    case pointerButtonsUnique
    /// `ContinuousScroll` had `(0, 0)` delta without `ended` or `cancelled` phase.
    case continuousScrollEmpty
    /// `DiscreteScroll` had `(0, 0)` delta.
    case discreteScrollEmpty
    /// `TextCommit.text` contained a NUL (`\0`) byte.
    case textCommitNul
    /// `TextDelete` deleted 0 units (`before == 0 && after == 0`).
    case textDeleteEmpty
    /// `AudioPacket.samples` was not one of `[120, 240, 480, 960, 1920, 2880]`.
    case audioSamples(UInt32)
    /// `TabletMotion` carried no samples, no tip change, and no button changes.
    case tabletMotionEmpty
    /// `TabletMotion.buttons` listed the same button more than once.
    case tabletButtonsUnique

    public var description: String {
        switch self {
        case .truncated:
            return "framed message ended early"
        case .overlongVarint:
            return "overlong or non-canonical varint"
        case .overMaxMessage(let length):
            return "message length \(length) exceeds max \(maxMessage)"
        case .wireDecode(let message):
            return "protobuf wire decode failed: \(message)"
        case .unknownField:
            return "unknown field or closed enum value"
        case .missingOneof(let field):
            return "missing required oneof: \(field)"
        case .missingRequired(let field):
            return "missing required field: \(field)"
        case .outOfRange(let field):
            return "value out of range: \(field)"
        case .invalidLength(let field):
            return "invalid length: \(field)"
        case .invalidPattern(let field):
            return "invalid pattern: \(field)"
        case .duplicateItem(let field):
            return "duplicate item in \(field)"
        case .cursorPixels:
            return "cursor bgra does not match width*height*4"
        case .cursorHot:
            return "cursor hot spot is outside the image"
        case .selectionUnique:
            return "duplicate MIME type in selection"
        case .selectionTooLarge(let total):
            return "selection total \(total) bytes exceeds \(maxSelectionBytes)"
        case .representationText:
            return "text/ MIME must carry UTF-8 text; other MIME must carry bytes"
        case .linkScheme:
            return "link scheme must be http:// or https://"
        case .linkURI:
            return "link is not a valid RFC 3986 URI"
        case .linkWithoutHost:
            return "link must have a non-empty host"
        case .pointerEmpty:
            return "pointer frame changes nothing"
        case .pointerButtonsUnique:
            return "duplicate button in pointer frame"
        case .continuousScrollEmpty:
            return "non-terminal continuous scroll must move"
        case .discreteScrollEmpty:
            return "discrete scroll must move"
        case .textCommitNul:
            return "committed text contains NUL"
        case .textDeleteEmpty:
            return "text delete must delete at least 1 unit"
        case .audioSamples(let samples):
            return "unsupported 48 kHz Opus samples: \(samples)"
        case .tabletMotionEmpty:
            return "tablet motion changes nothing"
        case .tabletButtonsUnique:
            return "duplicate button in tablet motion"
        }
    }
}
