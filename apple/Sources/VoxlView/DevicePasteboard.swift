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

        func readSelection() -> Selection? {
            var candidates: [(mime: String, payload: RepresentationPayload)] = []

            if board.hasStrings {
                guard let text = board.string else { return nil }
                if !text.isEmpty {
                    candidates.append(("text/plain", .text(text)))
                }
            }

            let hasPlainText = !candidates.isEmpty

            for typeID in board.types {
                guard let utType = UTType(typeID),
                    let mime = ClipboardMIME.mime(for: utType)
                else { continue }
                if hasPlainText && mime == ClipboardMIME.plainText { continue }
                guard let data = board.data(forPasteboardType: typeID), !data.isEmpty else {
                    continue
                }
                if mime.isText {
                    if let text = String(data: data, encoding: .utf8), !text.isEmpty {
                        candidates.append((mime.rawValue, .text(text)))
                    }
                } else {
                    candidates.append((mime.rawValue, .bytes(data)))
                }
            }

            if !hasPlainText, board.hasURLs {
                guard let url = board.url else { return nil }
                let text = url.absoluteString
                if !text.isEmpty {
                    candidates.append(("text/plain", .text(text)))
                }
            }

            if !candidates.contains(where: { $0.mime == "image/png" || $0.mime == "image/jpeg" }),
                board.hasImages,
                let png = board.image?.pngData(),
                !png.isEmpty
            {
                candidates.append(("image/png", .bytes(png)))
            }

            return ClipboardMIME.buildSelection(from: candidates)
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
