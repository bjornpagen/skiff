// A file the desktop opens (`voxl open`), handed to the device's own apps: the app shows
// nothing of it itself. The file is read whole from the desktop's files (`DesktopFiles`),
// its own folder the root; saved under its own name in a folder the Files app shows (the
// app's Documents, which its Info.plist shares), replacing what was saved there by that
// name; and opened in the Files app by the Files app's own scheme, `shareddocuments`, the
// file's path after it. Only the file comes: what sits beside it on the desktop does not.
import Foundation

/// Why a file the desktop opened was not handed on, said in a line.
public enum Unhanded: Error, Equatable, Sendable {
    /// Nothing on the device reaches the desktop's files.
    case unserved
    /// The desktop's files did not give it: they refused, or the way to them failed.
    case unfetched(FilesFault)
    /// It could not be saved on the device, and what the system said.
    case unsaved(String)
    /// The Files app did not take it.
    case unopened

    /// In plain words.
    public var why: String {
        switch self {
        case .unserved: "This desktop's files aren't reachable from this device."
        case .unfetched(let fault): fault.why
        case .unsaved(let why): "It could not be saved on this device: \(why)"
        case .unopened: "The Files app did not open it."
        }
    }
}

extension DesktopFile {
    /// The file, read whole from `files` under its own folder, and saved in `documents`
    /// under its own name, replacing one of that name: the Files app's URL of it, which
    /// opens it there.
    public func receive(from files: some DesktopFiles, into documents: URL) async throws(Unhanded) -> URL {
        let bytes: [UInt8]
        do throws(FilesFault) {
            bytes = try await files.read(root: folder, path: name).whole()
        } catch {
            throw .unfetched(error)
        }
        // The name is one part of a path, never `.` or `..` (`DesktopFile`): it stays in
        // the folder.
        let saved = documents.appending(path: name, directoryHint: .notDirectory)
        do { try Data(bytes).write(to: saved, options: .atomic) } catch {
            throw .unsaved(error.localizedDescription)
        }
        guard let opens = URL(string: "shareddocuments://" + saved.path(percentEncoded: true)) else {
            throw .unopened
        }
        return opens
    }
}
