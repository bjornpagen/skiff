import Foundation
import SkiffWire

#if canImport(UniformTypeIdentifiers)
    import UniformTypeIdentifiers
#endif

/// Canonical bare MIME-type normalization and `UTType` mapping for `SkiffWire.Selection`.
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
    /// against `SkiffWire.MimeType`.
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
    /// - if `"text/html"` is present without `"text/plain"`, synthesizes `"text/plain"` so
    ///   terminal and plain-text X11 clients can paste HTML-only copies (e.g. Safari artifacts),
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

        if !seen.contains(plainText),
            let htmlRep = deduped.first(where: { $0.mime == html }),
            case .text(let htmlString) = htmlRep.payload,
            let fallbackText = plainText(fromHTML: htmlString),
            let plainRep = try? Representation.text(mime: plainText, fallbackText)
        {
            seen.insert(plainText)
            deduped.append(plainRep)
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

    /// Extracts readable UTF-8 plain text from an HTML fragment without invoking WebKit on
    /// `@MainActor`, used when Safari or a web artifact populates `public.html` without plain text.
    public static func plainText(fromHTML html: String) -> String? {
        var stripped = html
        for tag in ["script", "style"] {
            while let open = stripped.range(
                of: "<\(tag)", options: [.caseInsensitive])
            {
                let searchRange = open.lowerBound..<stripped.endIndex
                if let close = stripped.range(
                    of: "</\(tag)>", options: [.caseInsensitive], range: searchRange)
                {
                    stripped.removeSubrange(open.lowerBound..<close.upperBound)
                } else {
                    stripped.removeSubrange(open.lowerBound..<stripped.endIndex)
                }
            }
        }

        var out = ""
        out.reserveCapacity(stripped.count)
        var i = stripped.startIndex
        while i < stripped.endIndex {
            if stripped[i] == "<" {
                let tagStart = stripped.index(after: i)
                if let close = stripped[tagStart...].firstIndex(of: ">") {
                    let rawTag = stripped[tagStart..<close]
                        .trimmingCharacters(in: .whitespacesAndNewlines)
                        .lowercased()
                    let name = rawTag.split(whereSeparator: { $0.isWhitespace || $0 == "/" }).first
                    let isClosing = rawTag.hasPrefix("/")
                    if name == "br"
                        || (isClosing && ["p", "div", "li", "tr", "pre", "h1", "h2", "h3", "h4", "h5", "h6"].contains(name ?? ""))
                    {
                        if !out.hasSuffix("\n") { out.append("\n") }
                    }
                    i = stripped.index(after: close)
                    continue
                }
            }
            out.append(stripped[i])
            i = stripped.index(after: i)
        }

        let decoded = decodeHTMLEntities(out)
        let trimmed = decoded.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? nil : trimmed
    }

    private static func decodeHTMLEntities(_ text: String) -> String {
        guard text.contains("&") else { return text }
        var out = ""
        out.reserveCapacity(text.count)
        var i = text.startIndex
        while i < text.endIndex {
            if text[i] == "&",
                let semi = text[text.index(after: i)...].firstIndex(of: ";")
            {
                let entity = String(text[text.index(after: i)..<semi])
                if let replacement = decodeSingleHTMLEntity(entity) {
                    out.append(replacement)
                    i = text.index(after: semi)
                    continue
                }
            }
            out.append(text[i])
            i = text.index(after: i)
        }
        return out
    }

    private static func decodeSingleHTMLEntity(_ entity: String) -> String? {
        switch entity {
        case "amp": return "&"
        case "lt": return "<"
        case "gt": return ">"
        case "quot": return "\""
        case "apos": return "'"
        case "nbsp": return " "
        default:
            if entity.hasPrefix("#x") || entity.hasPrefix("#X"),
                let value = UInt32(entity.dropFirst(2), radix: 16),
                let scalar = UnicodeScalar(value)
            {
                return String(scalar)
            }
            if entity.hasPrefix("#"),
                let value = UInt32(entity.dropFirst(1), radix: 10),
                let scalar = UnicodeScalar(value)
            {
                return String(scalar)
            }
            return nil
        }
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

/// Outcome of reading the platform pasteboard.
///
/// Distinguishes a genuinely empty/unsupported pasteboard (`.empty`) from a read denied or
/// transiently unavailable from UIKit/pasteboardd (`.denied`) so `ClipboardRegister` never
/// permanently suppresses a `changeCount` after a transient or denied read.
public enum PasteboardRead: Equatable, Sendable {
    case selection(Selection)
    case empty
    case denied
}

/// Platform pasteboard seam for `ClipboardRegister`.
public protocol Pasteboard {
    var changeCount: Int { get }
    var isConcealed: Bool { get }
    func readSelection() -> PasteboardRead
    func write(_ selection: Selection)
}

/// Why a client is asking to sync the device pasteboard to the remote desktop.
public enum ClipboardTrigger: Equatable, Sendable {
    /// Re-deliver an already-cached local selection (e.g. on reconnect) without ever
    /// reading the platform pasteboard or triggering an OS paste permission prompt.
    case cachedOnly
    /// Speculative sync on an ambiguous action (e.g. right-click or macOS window focus).
    /// Reads an unseen `changeCount` at most once and respects `.denied(changeCount)` for
    /// the entire lifetime of that copy.
    case automatic
    /// Explicit user paste intent (e.g. `Ctrl+V`, `Shift+Insert`, 3-finger middle-click,
    /// KeyBar `Ctrl+v`). Retries a previously `.denied(changeCount)` so the user can approve
    /// pasting an item they earlier declined.
    case explicitPaste
}

/// Tracks the device pasteboard's `changeCount` and provenance so:
/// - inbound desktop selections written by `take(_:into:)` are never echoed back (even across
///   reconnects),
/// - concealed pasteboard entries (`org.nspasteboard.ConcealedType`) are never read or sent,
/// - a cached local clipboard is re-delivered once per open session on `.cachedOnly` reconnects
///   without re-reading `UIPasteboard`,
/// - a `.denied(changeCount)` is permanently silenced for `.cachedOnly` and `.automatic` triggers
///   (making modal alert loops unrepresentable) and only retried on `.explicitPaste` or a new
///   `changeCount`, and
/// - `offer(_:session:trigger:)` only consumes a `changeCount` when a session is `.open` (keyed),
///   so detached or still-connecting sessions never drop a clipboard change into the void.
public struct ClipboardRegister: Sendable {
    public enum SessionState: Equatable, Sendable {
        case detached
        case connecting(UInt64)
        case open(UInt64)
    }

    public enum Lookup: Equatable, Sendable {
        case skip
        case send(Selection)
        case readNeeded
    }

    private enum Entry: Equatable, Sendable {
        case nothing
        case remote(changeCount: Int)
        case concealed(changeCount: Int)
        case empty(changeCount: Int)
        case denied(changeCount: Int)
        case local(changeCount: Int, selection: Selection, syncedSession: UInt64)
    }

    private var entry = Entry.nothing

    public init() {}

    public mutating func take(_ selection: Selection, into board: some Pasteboard) {
        let before = board.changeCount
        board.write(selection)
        let after = board.changeCount
        if after != before {
            entry = .remote(changeCount: after)
        }
    }

    /// O(1) metadata check determining whether `changeCount` can be skipped, sent from cache,
    /// or requires reading the platform pasteboard (potentially off `@MainActor`).
    public mutating func lookup(
        changeCount now: Int,
        session: SessionState,
        trigger: ClipboardTrigger
    ) -> Lookup {
        guard case .open(let sessionID) = session else { return .skip }
        switch (entry, trigger) {
        case (.remote(let count), _) where count == now,
            (.concealed(let count), _) where count == now,
            (.empty(let count), _) where count == now:
            return .skip
        case (.local(let count, let selection, let syncedSession), _) where count == now:
            guard syncedSession != sessionID else { return .skip }
            entry = .local(changeCount: now, selection: selection, syncedSession: sessionID)
            return .send(selection)
        case (.denied(let count), .cachedOnly) where count == now,
            (.denied(let count), .automatic) where count == now:
            return .skip
        case (.denied(let count), .explicitPaste) where count == now:
            return .readNeeded
        case (.nothing, .cachedOnly),
            (.remote, .cachedOnly),
            (.concealed, .cachedOnly),
            (.empty, .cachedOnly),
            (.denied, .cachedOnly),
            (.local, .cachedOnly):
            return .skip
        case (.nothing, .automatic),
            (.remote, .automatic),
            (.concealed, .automatic),
            (.empty, .automatic),
            (.denied, .automatic),
            (.local, .automatic),
            (.nothing, .explicitPaste),
            (.remote, .explicitPaste),
            (.concealed, .explicitPaste),
            (.empty, .explicitPaste),
            (.denied, .explicitPaste),
            (.local, .explicitPaste):
            return .readNeeded
        }
    }

    public mutating func offer(
        _ board: some Pasteboard,
        session: SessionState,
        trigger: ClipboardTrigger
    ) -> Selection? {
        guard case .open(let sessionID) = session else { return nil }
        let now = board.changeCount
        switch lookup(changeCount: now, session: session, trigger: trigger) {
        case .skip:
            return nil
        case .send(let selection):
            return selection
        case .readNeeded:
            if board.isConcealed {
                entry = .concealed(changeCount: now)
                return nil
            }
            switch board.readSelection() {
            case .selection(let selection):
                entry = .local(changeCount: now, selection: selection, syncedSession: sessionID)
                return selection
            case .empty:
                entry = .empty(changeCount: now)
                return nil
            case .denied:
                entry = .denied(changeCount: now)
                return nil
            }
        }
    }

    public mutating func recordConcealed(changeCount: Int) {
        entry = .concealed(changeCount: changeCount)
    }

    public mutating func recordEmpty(changeCount: Int) {
        switch entry {
        case .remote(let count) where count == changeCount,
            .concealed(let count) where count == changeCount,
            .local(let count, _, _) where count == changeCount:
            return
        case .nothing, .remote, .concealed, .empty, .denied, .local:
            entry = .empty(changeCount: changeCount)
        }
    }

    public mutating func recordDenied(changeCount: Int) {
        switch entry {
        case .remote(let count) where count == changeCount,
            .concealed(let count) where count == changeCount,
            .local(let count, _, _) where count == changeCount:
            return
        case .nothing, .remote, .concealed, .empty, .denied, .local:
            entry = .denied(changeCount: changeCount)
        }
    }

    public mutating func recordLocal(
        _ selection: Selection,
        changeCount: Int,
        sessionID: UInt64
    ) -> Bool {
        switch entry {
        case .remote(let count) where count == changeCount,
            .concealed(let count) where count == changeCount:
            return false
        case .local(let count, _, let syncedSession)
            where count == changeCount && syncedSession == sessionID:
            return false
        case .nothing, .remote, .concealed, .empty, .denied, .local:
            entry = .local(changeCount: changeCount, selection: selection, syncedSession: sessionID)
            return true
        }
    }
}
