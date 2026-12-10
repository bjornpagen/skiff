#if canImport(UIKit)
    import Foundation
    import Skiff
    import SkiffWire
    import UIKit
    import UniformTypeIdentifiers

    /// Bridges `UIPasteboard.general` to canonical bare MIME `SkiffWire.Selection`.
    struct DevicePasteboard: Pasteboard {
        private static let concealedType = "org.nspasteboard.ConcealedType"
        /// Image formats that Linux X11/Wayland clients generally cannot consume directly and
        /// should be transcoded to PNG when no compressed PNG/JPEG representation exists.
        private static let transcodeImageMimes: Set<String> = [
            "image/heic",
            "image/heif",
            "image/tiff",
            "image/bmp",
            "image/x-ms-bmp",
        ]

        private let board = UIPasteboard.general

        var changeCount: Int { board.changeCount }

        var isConcealed: Bool {
            board.contains(pasteboardTypes: [Self.concealedType], inItemSet: nil)
        }

        /// Metadata-only check whether the pasteboard contains anything worth reading off `@MainActor`.
        var hasReadableContent: Bool {
            if board.hasStrings || board.hasURLs || board.hasImages { return true }
            return board.types.contains { typeID in
                guard let utType = UTType(typeID) else { return false }
                return ClipboardMIME.mime(for: utType) != nil
            }
        }

        /// Whether the pasteboard advertises an image without an already-compressed PNG/JPEG
        /// representation (e.g. HEIC/TIFF), requiring PNG transcoding off `@MainActor`.
        var needsAsyncImageTranscode: Bool {
            Self.needsImageTranscode(hasImages: board.hasImages, types: board.types)
        }

        func readSelection() -> PasteboardRead {
            Self.readFromGeneralPasteboard(allowImageTranscode: false)
        }

        /// Reads `UIPasteboard.general` off `@MainActor`, including HEIC/TIFF -> PNG transcode
        /// when no PNG/JPEG representation is advertised.
        static func readSelectionOffMain(allowImageTranscode: Bool) -> PasteboardRead {
            readFromGeneralPasteboard(allowImageTranscode: allowImageTranscode)
        }

        private static func needsImageTranscode(hasImages: Bool, types: [String]) -> Bool {
            guard hasImages else { return false }
            for typeID in types {
                guard let utType = UTType(typeID), let mime = ClipboardMIME.mime(for: utType) else {
                    continue
                }
                if mime == ClipboardMIME.png || mime == ClipboardMIME.jpeg {
                    return false
                }
            }
            return true
        }

        private static func readFromGeneralPasteboard(allowImageTranscode: Bool) -> PasteboardRead {
            let board = UIPasteboard.general
            let hasStrings = board.hasStrings
            let hasURLs = board.hasURLs
            let hasImages = board.hasImages
            let types = board.types
            let wantsTranscode = needsImageTranscode(hasImages: hasImages, types: types)

            let supportedTypes: [(typeID: String, utType: UTType, mime: MimeType)] = types.compactMap {
                typeID in
                guard let utType = UTType(typeID), let mime = ClipboardMIME.mime(for: utType) else {
                    return nil
                }
                // Never emit raw HEIC/HEIF (or uncompressed TIFF/BMP when we can transcode to PNG);
                // transcode to standard `image/png` instead so X11/Wayland apps can paste it cleanly.
                if transcodeImageMimes.contains(mime.rawValue) {
                    return nil
                }
                return (typeID, utType, mime)
            }

            // Metadata-only early exit: never triggers an iOS paste banner when empty/unsupported.
            guard hasStrings || hasURLs || hasImages || !supportedTypes.isEmpty else {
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
                        if let text = decodeText(rawData, utType: entry.utType), !text.isEmpty {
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
                            if let text = decodeText(data, utType: entry.utType), !text.isEmpty {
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

            if allowImageTranscode && wantsTranscode {
                if let image = board.image {
                    if let png = image.pngData(), !png.isEmpty {
                        candidates.append(("image/png", .bytes(png)))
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
