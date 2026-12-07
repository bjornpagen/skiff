// The desktop's files, from the device: its folders browsed from the one its hello names,
// a file or a folder (zipped) downloaded to the device and handed to the system's share
// sheet, which saves it to Files or wherever else, and files from the device uploaded into
// the folder in front. Every request is asked of the desktop's files (`DesktopFiles`),
// under the root the hello names.
import SwiftUI
import UniformTypeIdentifiers
import Voxl

/// Where the desktop's files are browsed, and how.
struct FilesPlace {
    let files: any DesktopFiles
    /// The shared folder, and the folder under it to begin in, as the hello says.
    let shared: Hello.Files
}

struct FilesBrowser: View {
    let place: FilesPlace
    let done: () -> Void
    /// The folders opened, each by its path under the root, after the first.
    @State private var path: [String] = []

    var body: some View {
        NavigationStack(path: $path) {
            FolderView(place: place, folder: place.shared.dir)
                .navigationDestination(for: String.self) { folder in
                    FolderView(place: place, folder: folder)
                }
                .toolbar {
                    ToolbarItem(placement: .cancellationAction) { Button("Done", action: done) }
                }
        }
    }
}

/// A file downloaded to the device, to be handed on.
private struct Downloaded: Identifiable {
    let id = UUID()
    let url: URL
}

/// One folder of the desktop's, by its path under the root.
private struct FolderView: View {
    let place: FilesPlace
    let folder: String

    private enum Listing {
        case asking
        case listed([FilesEntry])
        case refused(String)
    }

    /// What is being done that the folder waits for.
    private enum Work: Equatable {
        case none
        case downloading(String)
        case uploading(Int)
    }

    @State private var listing = Listing.asking
    @State private var work = Work.none
    @State private var picking = false
    @State private var downloaded: Downloaded?
    @State private var fault: String?

    var body: some View {
        Group {
            switch listing {
            case .asking: ProgressView()
            case .refused(let why):
                ContentUnavailableView {
                    Label("This folder cannot be listed.", systemImage: "folder.badge.questionmark")
                } description: {
                    Text(why).font(.footnote.monospaced())
                } actions: {
                    Button("Try again") { Task { await list() } }.buttonStyle(.glassProminent)
                }
            case .listed(let entries) where entries.isEmpty:
                ContentUnavailableView("This folder is empty.", systemImage: "folder")
            case .listed(let entries):
                List(entries.sorted(by: FolderView.listed), id: \.name) { entry in
                    row(entry)
                }
            }
        }
        .navigationTitle(folder.isEmpty ? place.shared.root : (folder as NSString).lastPathComponent)
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItem(placement: .primaryAction) {
                Button { picking = true } label: { Label("Upload", systemImage: "square.and.arrow.up") }
                    .disabled(work != .none)
            }
        }
        .overlay {
            switch work {
            case .none: EmptyView()
            case .downloading(let name): Busy(what: "Downloading \(name)")
            case .uploading(let count): Busy(what: count == 1 ? "Uploading a file" : "Uploading \(count) files")
            }
        }
        .fileImporter(isPresented: $picking, allowedContentTypes: [.item], allowsMultipleSelection: true) {
            picked in
            switch picked {
            case .success(let urls): Task { await upload(urls) }
            case .failure(let error): fault = error.localizedDescription
            }
        }
        .sheet(item: $downloaded) { file in ShareSheet(url: file.url) }
        .alert(
            "That could not be done.", isPresented: Binding(get: { fault != nil }, set: { if !$0 { fault = nil } }),
            presenting: fault
        ) { _ in
            Button("OK") {}
        } message: { why in
            Text(why)
        }
        .task { await list() }
        .refreshable { await list() }
    }

    @ViewBuilder private func row(_ entry: FilesEntry) -> some View {
        let path = FolderView.join(folder, entry.name)
        switch entry.kind {
        case .folder:
            NavigationLink(value: path) {
                Label(entry.name, systemImage: "folder")
            }
            .contextMenu {
                Button("Download as a zip", systemImage: "arrow.down.circle") { Task { await download(path) } }
            }
        case .file(let size):
            Button { Task { await download(path) } } label: {
                HStack {
                    Label(entry.name, systemImage: "doc")
                    Spacer()
                    Text(Int64(clamping: size), format: .byteCount(style: .file)).foregroundStyle(.secondary)
                }
            }
            .disabled(work != .none)
        }
    }

    /// The order entries are listed in for people: folders first, then by name.
    private static func listed(_ one: FilesEntry, before other: FilesEntry) -> Bool {
        switch (one.kind, other.kind) {
        case (.folder, .file): return true
        case (.file, .folder): return false
        case (.folder, .folder), (.file, .file):
            return one.name.localizedStandardCompare(other.name) == .orderedAscending
        }
    }

    /// A path under the root: a name in a folder, the root's own names alone.
    private static func join(_ folder: String, _ name: String) -> String {
        folder.isEmpty ? name : "\(folder)/\(name)"
    }

    private func list() async {
        do throws(FilesFault) {
            listing = .listed(try await place.files.list(root: place.shared.root, path: folder).entries)
        } catch {
            listing = .refused(error.why)
        }
    }

    /// Downloads the file or the folder at `path` to the device, and hands it to the share
    /// sheet.
    private func download(_ path: String) async {
        work = .downloading((path as NSString).lastPathComponent)
        defer { work = .none }
        do throws(FilesFault) {
            let reading = try await place.files.read(root: place.shared.root, path: path)
            let bytes = try await reading.whole()
            let folder = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
            let url = folder.appending(path: reading.download.name)
            do {
                try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
                try Data(bytes).write(to: url)
            } catch {
                fault = error.localizedDescription
                return
            }
            downloaded = Downloaded(url: url)
        } catch {
            fault = error.why
        }
    }

    /// Uploads the files picked on the device into this folder, each under its own name or
    /// the one the desktop gives it beside one taken; then lists the folder again.
    private func upload(_ urls: [URL]) async {
        work = .uploading(urls.count)
        defer { work = .none }
        for url in urls {
            let reached = url.startAccessingSecurityScopedResource()
            defer { if reached { url.stopAccessingSecurityScopedResource() } }
            let bytes: Data
            do { bytes = try Data(contentsOf: url) } catch {
                fault = error.localizedDescription
                break
            }
            do throws(FilesFault) {
                _ = try await place.files.write(
                    root: place.shared.root, folder: folder, name: url.lastPathComponent, bytes: Array(bytes))
            } catch {
                fault = error.why
                break
            }
        }
        await list()
    }
}

/// What a folder waits for, on the system's glass over it.
private struct Busy: View {
    let what: String

    var body: some View {
        VStack(spacing: 12) {
            ProgressView()
            Text(what).font(.callout)
        }
        .padding(24)
        .glassEffect(.regular, in: .rect(cornerRadius: 20))
    }
}

/// The system's share sheet, for a file on the device: Save to Files is among what it
/// offers.
private struct ShareSheet: UIViewControllerRepresentable {
    let url: URL

    func makeUIViewController(context: Context) -> UIActivityViewController {
        UIActivityViewController(activityItems: [url], applicationActivities: nil)
    }

    func updateUIViewController(_ controller: UIActivityViewController, context: Context) {}
}
