import Foundation
import VoxlWire

#if canImport(UniformTypeIdentifiers)
    import UniformTypeIdentifiers
#endif

/// Canonical bare MIME-type normalization and `UTType` mapping for `VoxlWire.Selection`.
public enum ClipboardMIME {
    public static let plainText = knownMime("text/plain")
    public static let html = knownMime("text/html")
    public static let png = knownMime("image/png")
    public static let jpeg = knownMime("image/jpeg")

    private static func knownMime(_ value: String) -> MimeType {
        do throws(ProtocolError) {
            return try MimeType(value)
        } catch {
            preconditionFailure("known MIME type '\(value)' failed validation: \(error)")
        }
    }

    private static let uncompressedImages: Set<String> = [
        "image/tiff",
        "image/bmp",
        "image/x-ms-bmp",
    ]

    /// Strips any `;parameter=...` suffix, trims ASCII whitespace, lowercases, and validates
    /// against `VoxlWire.MimeType`.
    public static func canonicalize(_ raw: String) -> MimeType? {
        let bare = raw.split(separator: ";", maxSplits: 1, omittingEmptySubsequences: false)
            .first?
            .trimmingCharacters(in: .whitespacesAndNewlines)
            .lowercased() ?? ""
        return try? MimeType(bare)
    }

    #if canImport(UniformTypeIdentifiers)
        /// Maps an Apple `UTType` to its canonical bare MIME type.
        ///
        /// `UTType.utf8PlainText` and `UTType.plainText` always normalize to bare `"text/plain"`.
        public static func mime(for type: UTType) -> MimeType? {
            if type == .utf8PlainText || type == .plainText || type == .utf16PlainText
                || type == .utf16ExternalPlainText
            {
                return plainText
            }
            if type == .html { return html }
            if type == .png { return png }
            if type == .jpeg { return jpeg }
            guard let preferred = type.preferredMIMEType else { return nil }
            return canonicalize(preferred)
        }

        /// Maps a canonical bare MIME type back to an Apple `UTType`.
        public static func utType(for mime: MimeType) -> UTType? {
            if mime == plainText { return .utf8PlainText }
            if mime == html { return .html }
            if mime == png { return .png }
            if mime == jpeg { return .jpeg }
            return UTType(mimeType: mime.rawValue)
        }
    #endif

    /// Builds a valid `Selection` from raw candidate `(mime, payload)` entries:
    /// - canonicalizes every MIME type to bare lowercase `type/subtype`,
    /// - deduplicates by canonical MIME type (keeping first occurrence),
    /// - drops redundant uncompressed `image/tiff` / `image/bmp` when `image/png` or `image/jpeg` exists,
    /// - prefers `text/plain`, `text/html`, `image/png`, `image/jpeg` when trimming to the 16 MiB cap
    ///   and 32-item limit.
    public static func buildSelection(
        from candidates: [(mime: String, payload: RepresentationPayload)]
    ) -> Selection? {
        var deduped: [Representation] = []
        var seen = Set<MimeType>()

        for (rawMime, rawPayload) in candidates {
            guard let mime = canonicalize(rawMime), !seen.contains(mime) else { continue }
            let normalizedPayload: RepresentationPayload
            switch (mime.isText, rawPayload) {
            case (true, .text(let s)):
                normalizedPayload = .text(s)
            case (true, .bytes(let data)):
                guard let s = String(data: data, encoding: .utf8) else { continue }
                normalizedPayload = .text(s)
            case (false, .bytes(let data)):
                normalizedPayload = .bytes(data)
            case (false, .text(let s)):
                normalizedPayload = .bytes(Data(s.utf8))
            }
            guard let rep = try? Representation(mime: mime, payload: normalizedPayload) else {
                continue
            }
            seen.insert(mime)
            deduped.append(rep)
        }

        let hasCompressedImage = deduped.contains { $0.mime == png || $0.mime == jpeg }
        if hasCompressedImage {
            deduped.removeAll { uncompressedImages.contains($0.mime.rawValue) }
        }

        let prioritized = deduped.enumerated().sorted { lhs, rhs in
            let lp = priority(of: lhs.element.mime)
            let rp = priority(of: rhs.element.mime)
            return lp != rp ? lp < rp : lhs.offset < rhs.offset
        }.map(\.element)

        var chosen: [Representation] = []
        var totalBytes = 0
        for rep in prioritized {
            guard chosen.count < Selection.maxItems else { break }
            let nextTotal = totalBytes + rep.byteLength
            guard nextTotal <= maxSelectionBytes else { continue }
            chosen.append(rep)
            totalBytes = nextTotal
        }

        guard !chosen.isEmpty else { return nil }
        return try? Selection(representations: chosen)
    }

    private static func priority(of mime: MimeType) -> Int {
        switch mime.rawValue {
        case "text/plain": 0
        case "text/html": 1
        case "image/png": 2
        case "image/jpeg": 3
        default: 4
        }
    }
}

/// Platform pasteboard seam for `ClipboardRegister`.
public protocol Pasteboard {
    var changeCount: Int { get }
    var isConcealed: Bool { get }
    func readSelection() -> Selection?
    func write(_ selection: Selection)
}

/// Tracks the last accounted `Pasteboard.changeCount` so inbound desktop clipboards are
/// never echoed back and concealed entries are never read.
public struct ClipboardRegister: Sendable {
    private enum Accounted: Equatable, Sendable {
        case nothing
        case count(Int)
    }

    private var accounted = Accounted.nothing

    public init() {}

    public mutating func take(_ selection: Selection, into board: some Pasteboard) {
        board.write(selection)
        accounted = .count(board.changeCount)
    }

    public mutating func offer(_ board: some Pasteboard) -> Selection? {
        let now = Accounted.count(board.changeCount)
        guard accounted != now else { return nil }
        accounted = now
        if board.isConcealed { return nil }
        return board.readSelection()
    }
}
