// A file the desktop opens, shown on the device: a web view whose every request is fetched
// from the desktop's files service, each on a connection of its own, under the file's own
// folder. A page loads what sits beside and below it there, and what it loads from the web
// (https, a CDN's scripts and fonts) comes from the web as in any browser; nothing outside
// the folder is reached (`FileFolder`, and the service, whose root the folder is). The web
// view shows what WebKit shows: pages, pictures, PDFs, text.
import SwiftUI
import Voxl
import VoxlSockets
import WebKit

/// The scheme the desktop's files are loaded from in a viewer: `voxl-file://desktop/<path>`,
/// the path under the opened file's folder.
private let scheme = "voxl-file"

/// The opened file's URL in its viewer, if its name makes one.
private func address(of folder: FileFolder) -> URL? {
    var components = URLComponents()
    components.scheme = scheme
    components.host = "desktop"
    components.path = "/" + folder.opened
    return components.url
}

/// The viewer of a file the desktop opened.
struct FileViewer: View {
    let file: DesktopFile
    let files: FilesSocket
    let done: () -> Void

    var body: some View {
        NavigationStack {
            Group {
                let folder = FileFolder(of: file)
                if let url = address(of: folder) {
                    FolderWebView(folder: folder, files: files, url: url).ignoresSafeArea(edges: .bottom)
                } else {
                    Unshown(title: "This file's name makes no address to show it at.", cause: file.path)
                }
            }
            .navigationTitle(file.name)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) { Button("Done", action: done) }
            }
        }
    }
}

/// What is said in place of a file that cannot be shown.
struct Unshown: View {
    let title: String
    let cause: String

    var body: some View {
        ContentUnavailableView {
            Label(title, systemImage: "doc.questionmark")
        } description: {
            Text(cause).font(.footnote.monospaced())
        }
    }
}

/// The desktop's files are not reachable from this device: its mount serves no files
/// socket.
struct FilesUnreachable: View {
    let file: DesktopFile
    let done: () -> Void

    var body: some View {
        NavigationStack {
            Unshown(title: "This desktop's files aren't reachable from this device yet.", cause: file.path)
                .navigationTitle(file.name)
                .navigationBarTitleDisplayMode(.inline)
                .toolbar {
                    ToolbarItem(placement: .confirmationAction) { Button("Done", action: done) }
                }
        }
    }
}

private struct FolderWebView: UIViewRepresentable {
    let folder: FileFolder
    let files: FilesSocket
    let url: URL

    func makeCoordinator() -> FolderScheme {
        FolderScheme(folder: folder, files: files)
    }

    func makeUIView(context: Context) -> WKWebView {
        let configuration = WKWebViewConfiguration()
        configuration.setURLSchemeHandler(context.coordinator, forURLScheme: scheme)
        let view = WKWebView(frame: .zero, configuration: configuration)
        view.isInspectable = true
        view.load(URLRequest(url: url))
        return view
    }

    func updateUIView(_ view: WKWebView, context: Context) {}
}

/// Answers a viewer's requests of the folder's scheme from the files service.
@MainActor
private final class FolderScheme: NSObject, WKURLSchemeHandler {
    private let folder: FileFolder
    private let files: FilesSocket

    /// A request WebKit has not stopped: asked of the service, or its bytes coming.
    private enum Loading {
        case asking
        case reading(any ByteStream)
    }

    private var loading: [ObjectIdentifier: Loading] = [:]

    init(folder: FileFolder, files: FilesSocket) {
        self.folder = folder
        self.files = files
    }

    func webView(_ webView: WKWebView, start task: any WKURLSchemeTask) {
        let id = ObjectIdentifier(task)
        guard let url = task.request.url else {
            task.didFailWithError(URLError(.badURL))
            return
        }
        do throws(FileFolder.Outside) {
            let request = try folder.request(for: url.path(percentEncoded: false))
            loading[id] = .asking
            Task { await load(request, url: url, for: task, id) }
        } catch {
            answer(task, url: url, status: 403, type: "text/plain", body: Array("outside the opened file's folder".utf8))
        }
    }

    func webView(_ webView: WKWebView, stop task: any WKURLSchemeTask) {
        switch loading.removeValue(forKey: ObjectIdentifier(task)) {
        case .reading(let stream)?: Task { await stream.close() }
        case .asking?, nil: break
        }
    }

    /// Whether WebKit still wants the request's answer.
    private func wanted(_ id: ObjectIdentifier) -> Bool {
        loading[id] != nil
    }

    private func load(_ request: FilesRequest, url: URL, for task: any WKURLSchemeTask, _ id: ObjectIdentifier) async {
        defer { loading[id] = nil }
        let answered: FilesSocket.Answered
        let download: FilesDownload
        do throws(FilesFault) {
            answered = try await files.ask(request)
            do throws(FilesFault) { download = try FilesDownload(answer: answered.line) } catch {
                await answered.stream.close()
                throw error
            }
        } catch {
            guard wanted(id) else { return }
            switch error {
            case .refused(let status, let why):
                answer(task, url: url, status: status, type: "text/plain", body: Array(why.utf8))
            case .malformed, .stream:
                task.didFailWithError(URLError(.cannotLoadFromNetwork, userInfo: [NSLocalizedDescriptionKey: error.why]))
            }
            return
        }
        guard wanted(id) else {
            await answered.stream.close()
            return
        }
        loading[id] = .reading(answered.stream)
        task.didReceive(response(url: url, status: 200, type: download.type, size: download.size))
        var count = UInt64(answered.after.count)
        if !answered.after.isEmpty { task.didReceive(Data(answered.after)) }
        while case .bytes(let bytes) = await answered.stream.read() {
            guard wanted(id) else { return }
            count += UInt64(bytes.count)
            task.didReceive(Data(bytes))
        }
        await answered.stream.close()
        guard wanted(id) else { return }
        switch download.size {
        case .bytes(let size) where size != count:
            task.didFailWithError(URLError(.networkConnectionLost))
        case .bytes, .unsaid:
            task.didFinish()
        }
    }

    /// A whole answer of the service's own: a refusal, with its status and its words.
    private func answer(_ task: any WKURLSchemeTask, url: URL, status: Int, type: String, body: [UInt8]) {
        task.didReceive(response(url: url, status: status, type: type, size: .bytes(UInt64(body.count))))
        task.didReceive(Data(body))
        task.didFinish()
    }

    /// The response a page sees: the status, and the file's media type as the desktop names
    /// it. The desktop's text is UTF-8, as a Linux desktop's is.
    private func response(url: URL, status: Int, type: String, size: FilesDownload.Size) -> URLResponse {
        var fields = ["Content-Type": type.hasPrefix("text/") ? "\(type); charset=utf-8" : type]
        switch size {
        case .bytes(let size): fields["Content-Length"] = "\(size)"
        case .unsaid: break
        }
        return HTTPURLResponse(url: url, statusCode: status, httpVersion: "HTTP/1.1", headerFields: fields)
            ?? URLResponse(url: url, mimeType: type, expectedContentLength: -1, textEncodingName: nil)
    }
}
