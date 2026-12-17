import Foundation
import WebKit

/// Serves `spiral-viz://app/…`, the only origin the visualizer's web view
/// loads from. It answers GETs for a fixed list of the runtime's own files,
/// and for the media files of the visualizer on show by their hash. It never
/// turns a path from a URL into a file path, and every answer carries a CSP.
///
/// Pack scripts don't come through here: the app reads them from its cache and
/// passes them to the runtime as text (see `VizStage`), which runs them in
/// its worker.
@MainActor
final class VizSchemeHandler: NSObject, WKURLSchemeHandler {
    static let scheme = "spiral-viz"
    static let host = "app"
    static let origin = "\(scheme)://\(host)"
    static let pageURL = URL(string: "\(origin)/index.html")!

    /// The visualizer worker's policy: no eval, no network, scripts only from
    /// here and the runtime's own blob. Same as the desktop's
    /// (`VIZ_WORKER_CSP` in `libs/viz-runtime`). The worker refuses to load
    /// pack code without it.
    static let workerCsp = "default-src 'none'; script-src 'self' blob:"
    /// The page runs only the runtime's script from here, starts only its
    /// worker from here and shows media from here. No eval, no network.
    static let pageCsp =
        "default-src 'none'; script-src 'self'; worker-src 'self'; img-src 'self'; media-src 'self'; style-src 'unsafe-inline'"
    /// Everything else: nothing at all.
    static let otherCsp = "default-src 'none'"

    struct Entry {
        let file: URL
        let type: String
        /// Nil only for a test's positive control.
        let csp: String?
    }

    /// The runtime's own files, by URL path. Fixed when the app starts.
    private let files: [String: Entry]
    /// The visualizer's media on show, by hash. Set by `VizStage`.
    var media: [String: VizMedia] = [:]
    #if DEBUG
        /// What was refused, for tests.
        private(set) var refused: [String] = []
    #endif
    /// Media answers still streaming. `stop` ends one; WebKit forbids
    /// touching a task after that.
    private var streaming: Set<ObjectIdentifier> = []
    /// Bytes read and sent at a time.
    nonisolated static let chunkBytes = 1 << 20

    /// Nil when the runtime bundle is missing from this build. `testFiles`
    /// adds a test's probe scripts to the table; the app passes none.
    init?(bundle: URL?, testFiles: [String: Entry] = [:]) {
        guard let bundle else { return nil }
        var files = [
            "/index.html": Entry(
                file: bundle.appending(path: "index.html"), type: "text/html; charset=utf-8", csp: Self.pageCsp),
            "/runtime.js": Entry(
                file: bundle.appending(path: "runtime.js"), type: "text/javascript; charset=utf-8",
                csp: Self.otherCsp),
            "/assets/vizRenderer.worker.js": Entry(
                file: bundle.appending(path: "assets/vizRenderer.worker.js"),
                type: "text/javascript; charset=utf-8", csp: Self.workerCsp),
        ]
        files.merge(testFiles) { runtime, _ in runtime }
        self.files = files
    }

    func webView(_ webView: WKWebView, start task: any WKURLSchemeTask) {
        let request = task.request
        guard let url = request.url, url.scheme == Self.scheme, url.host() == Self.host,
            request.httpMethod == nil || request.httpMethod == "GET", url.query() == nil
        else {
            return refuse(task, request.url)
        }
        let path = url.path(percentEncoded: true)
        if let entry = files[path] {
            guard let data = try? Data(contentsOf: entry.file) else { return refuse(task, url) }
            respond(task, url: url, status: 200, type: entry.type, csp: entry.csp, body: data, extra: [:])
            return
        }
        let prefix = "/media/"
        if path.hasPrefix(prefix), let file = media[String(path.dropFirst(prefix.count))] {
            serveMedia(task, url: url, file: file, range: request.value(forHTTPHeaderField: "Range"))
            return
        }
        refuse(task, url)
    }

    func webView(_ webView: WKWebView, stop task: any WKURLSchemeTask) {
        streaming.remove(ObjectIdentifier(task))
    }

    /// Media, with byte ranges: WebKit's video player asks for them. The file
    /// is read off the main actor and sent a chunk at a time, so a large image
    /// neither stalls the app nor sits in memory whole.
    private func serveMedia(_ task: any WKURLSchemeTask, url: URL, file: VizMedia, range: String?) {
        let size = file.size
        guard size > 0 else { return refuse(task, url) }
        var start: UInt64 = 0
        var end = size - 1
        var status = 200
        if let range {
            guard let parsed = Self.byteRange(range, size: size) else {
                respond(task, url: url, status: 416, type: "text/plain", csp: Self.otherCsp, body: Data(),
                        extra: ["Content-Range": "bytes */\(size)"])
                return
            }
            // At most 4 MiB a range: the player asks again for more.
            (start, end) = (parsed.0, min(parsed.1, parsed.0 + 4 << 20 - 1))
            status = 206
        }
        var headers = Self.headers(type: file.mediaType, csp: Self.otherCsp, length: end - start + 1)
        headers["Accept-Ranges"] = "bytes"
        if status == 206 { headers["Content-Range"] = "bytes \(start)-\(end)/\(size)" }
        let id = ObjectIdentifier(task)
        streaming.insert(id)
        let source = file.url
        let sendable = UncheckedTask(task)
        Task.detached(priority: .userInitiated) { [weak self] in
            let handle = try? FileHandle(forReadingFrom: source)
            defer { try? handle?.close() }
            let opened = (try? handle?.seek(toOffset: start)) != nil
            let went = await self?.begin(sendable, id: id, url: url, status: status, headers: headers, ok: opened)
            guard went == true, let handle else { return }
            var offset = start
            while offset <= end {
                let count = Int(min(UInt64(Self.chunkBytes), end - offset + 1))
                let chunk = (try? handle.read(upToCount: count)) ?? Data()
                let more = await self?.send(sendable, id: id, chunk: chunk, complete: chunk.count == count)
                guard more == true else { return }
                offset += UInt64(count)
            }
            await self?.finish(sendable, id: id)
        }
    }

    private func begin(
        _ task: UncheckedTask, id: ObjectIdentifier, url: URL, status: Int, headers: [String: String], ok: Bool
    ) -> Bool {
        guard streaming.contains(id) else { return false }
        guard ok else {
            streaming.remove(id)
            refuse(task.task, url)
            return false
        }
        task.task.didReceive(
            HTTPURLResponse(url: url, statusCode: status, httpVersion: "HTTP/1.1", headerFields: headers)!)
        return true
    }

    /// Sends one chunk. A short read (the file changed under us) fails the task.
    private func send(_ task: UncheckedTask, id: ObjectIdentifier, chunk: Data, complete: Bool) -> Bool {
        guard streaming.contains(id) else { return false }
        guard complete else {
            streaming.remove(id)
            task.task.didFailWithError(URLError(.cannotDecodeContentData))
            return false
        }
        task.task.didReceive(chunk)
        return true
    }

    private func finish(_ task: UncheckedTask, id: ObjectIdentifier) {
        guard streaming.remove(id) != nil else { return }
        task.task.didFinish()
    }

    /// `bytes=a-b`, `bytes=a-` or `bytes=-n`, within `size`.
    static func byteRange(_ header: String, size: UInt64) -> (UInt64, UInt64)? {
        guard header.hasPrefix("bytes="), !header.contains(",") else { return nil }
        let parts = header.dropFirst(6).split(separator: "-", omittingEmptySubsequences: false)
        guard parts.count == 2 else { return nil }
        if parts[0].isEmpty {
            guard let suffix = UInt64(parts[1]), suffix > 0 else { return nil }
            return (size - min(suffix, size), size - 1)
        }
        guard let start = UInt64(parts[0]), start < size else { return nil }
        if parts[1].isEmpty { return (start, size - 1) }
        guard let end = UInt64(parts[1]), end >= start else { return nil }
        return (start, min(end, size - 1))
    }

    private func respond(
        _ task: any WKURLSchemeTask, url: URL, status: Int, type: String, csp: String?, body: Data,
        extra: [String: String]
    ) {
        var headers = Self.headers(type: type, csp: csp, length: UInt64(body.count))
        headers.merge(extra) { _, extra in extra }
        let response = HTTPURLResponse(url: url, statusCode: status, httpVersion: "HTTP/1.1", headerFields: headers)!
        task.didReceive(response)
        task.didReceive(body)
        task.didFinish()
    }

    private static func headers(type: String, csp: String?, length: UInt64) -> [String: String] {
        var headers = [
            "Content-Type": type,
            "Content-Length": String(length),
            "Cache-Control": "no-store",
            "X-Content-Type-Options": "nosniff",
        ]
        headers["Content-Security-Policy"] = csp
        return headers
    }

    private func refuse(_ task: any WKURLSchemeTask, _ url: URL?) {
        #if DEBUG
            if refused.count < 100 { refused.append(url?.absoluteString ?? "?") }
        #endif
        task.didFailWithError(URLError(.fileDoesNotExist))
    }
}

/// A scheme task carried to the reading task and back. Only ever touched on
/// the main actor.
private struct UncheckedTask: @unchecked Sendable {
    let task: any WKURLSchemeTask
    init(_ task: any WKURLSchemeTask) { self.task = task }
}
