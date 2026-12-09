#if canImport(UIKit)
    import Foundation
    import UIKit
    import UniformTypeIdentifiers
    import Voxl
    import VoxlWire

    /// Bridges `UIPasteboard.general` to canonical bare MIME `VoxlWire.Selection`.
    struct DevicePasteboard: Pasteboard {
        private static let concealedType = "org.nspasteboard.ConcealedType"
        private let board = UIPasteboard.general

        var changeCount: Int { board.changeCount }

        var isConcealed: Bool {
            board.contains(pasteboardTypes: [Self.concealedType], inItemSet: nil)
        }

        func readSelection() -> PasteboardRead {
            let hasStrings = board.hasStrings
            let hasURLs = board.hasURLs
            let types = board.types
            let supportedTypes: [(typeID: String, utType: UTType, mime: MimeType)] = types.compactMap {
                typeID in
                guard let utType = UTType(typeID), let mime = ClipboardMIME.mime(for: utType) else {
                    return nil
                }
                return (typeID, utType, mime)
            }

            // Metadata-only early exit: never triggers an iOS paste banner when empty/unsupported.
            guard hasStrings || hasURLs || !supportedTypes.isEmpty else {
                return .empty
            }

            var candidates: [(mime: String, payload: RepresentationPayload)] = []
            var sawDeniedRead = false

            if hasStrings {
                // `board.strings` covers multi-item Safari copies in one IPC call; `nil` while
                // `hasStrings == true` signals a denied or transiently unavailable pasteboard read.
                guard let strings = board.strings else { return .denied }
                let joined = strings.filter { !$0.isEmpty }.joined(separator: "\n")
                if !joined.isEmpty {
                    candidates.append(("text/plain", .text(joined)))
                }
            }

            let hasPlainText = !candidates.isEmpty

            for entry in supportedTypes {
                if hasPlainText && entry.mime == ClipboardMIME.plainText { continue }
                if let rawData = board.data(forPasteboardType: entry.typeID) {
                    guard !rawData.isEmpty else { continue }
                    if entry.mime.isText {
                        if let text = Self.decodeText(rawData, utType: entry.utType), !text.isEmpty {
                            candidates.append((entry.mime.rawValue, .text(text)))
                        }
                    } else {
                        candidates.append((entry.mime.rawValue, .bytes(rawData)))
                    }
                } else if let value = board.value(forPasteboardType: entry.typeID) {
                    if let text = value as? String, !text.isEmpty {
                        if entry.mime.isText {
                            candidates.append((entry.mime.rawValue, .text(text)))
                        } else {
                            candidates.append((entry.mime.rawValue, .bytes(Data(text.utf8))))
                        }
                    } else if let data = value as? Data, !data.isEmpty {
                        if entry.mime.isText {
                            if let text = Self.decodeText(data, utType: entry.utType), !text.isEmpty {
                                candidates.append((entry.mime.rawValue, .text(text)))
                            }
                        } else {
                            candidates.append((entry.mime.rawValue, .bytes(data)))
                        }
                    } else if let url = value as? URL, !url.absoluteString.isEmpty, entry.mime.isText {
                        candidates.append((entry.mime.rawValue, .text(url.absoluteString)))
                    }
                } else {
                    sawDeniedRead = true
                }
            }

            if !candidates.contains(where: { $0.mime == "text/plain" }), hasURLs {
                if let urls = board.urls {
                    let joined = urls.map(\.absoluteString).filter { !$0.isEmpty }.joined(
                        separator: "\n")
                    if !joined.isEmpty {
                        candidates.append(("text/plain", .text(joined)))
                    }
                } else {
                    sawDeniedRead = true
                }
            }

            if let selection = ClipboardMIME.buildSelection(from: candidates) {
                return .selection(selection)
            }
            return sawDeniedRead ? .denied : .empty
        }

        /// Whether the pasteboard advertises an image without an already-compressed PNG/JPEG
        /// representation (e.g. HEIC/TIFF), suitable for off-main-actor PNG transcoding.
        var needsAsyncImageTranscode: Bool {
            guard board.hasImages else { return false }
            for typeID in board.types {
                guard let utType = UTType(typeID), let mime = ClipboardMIME.mime(for: utType) else {
                    continue
                }
                if mime == ClipboardMIME.png || mime == ClipboardMIME.jpeg {
                    return false
                }
            }
            return true
        }

        func snapshotImage() -> UIImage? {
            board.image
        }

        private static func decodeText(_ data: Data, utType: UTType) -> String? {
            if utType == .utf16PlainText || utType == .utf16ExternalPlainText {
                if let text = String(data: data, encoding: .utf16) { return text }
            }
            if let text = String(data: data, encoding: .utf8) { return text }
            return String(data: data, encoding: .utf16)
        }

        func write(_ selection: Selection) {
            var item: [String: Any] = [:]
            for rep in selection.representations {
                guard let utType = ClipboardMIME.utType(for: rep.mime) else { continue }
                switch rep.payload {
                case .text(let text):
                    item[utType.identifier] = text
                case .bytes(let data):
                    item[utType.identifier] = data
                }
            }
            if !item.isEmpty {
                board.setItems([item], options: [:])
            }
        }
    }
#endif
