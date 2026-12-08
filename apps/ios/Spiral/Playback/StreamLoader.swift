import AVFoundation
import UniformTypeIdentifiers

/// The bytes one loading request asks for, as AVFoundation puts it.
struct RequestedBytes: Equatable, Sendable {
    var requestedOffset: Int64
    var requestedLength: Int
    /// Where the next byte will be written: past `requestedOffset` once some
    /// of the request has been answered.
    var currentOffset: Int64
    var toEnd: Bool
}

/// What AVFoundation needs to know about a file before reading it.
struct ContentInfo: Equatable, Sendable {
    let uti: String
    let length: Int64
}

/// What the loader needs of an `AVAssetResourceLoadingRequest`, so tests can
/// stand one in. Only touched on the loader's queue.
protocol LoadingRequest: AnyObject {
    var streamURL: URL? { get }
    var wantsContentInfo: Bool { get }
    /// nil when the request only asks for content information.
    var requestedBytes: RequestedBytes? { get }
    var isCancelled: Bool { get }
    var isFinished: Bool { get }
    func fill(_ info: ContentInfo)
    func respond(_ data: Data)
    func finishLoading()
    func finishLoading(with error: (any Error)?)
}

/// Answers AVFoundation's loading requests for `spiral-stream://track/<id>`
/// with ranged GETs from the host. Nothing listens on a socket and no URL the
/// host would accept ever leaves the app, so AirPlay sends decoded audio.
///
/// All state is confined to `queue`, the queue AVFoundation calls the
/// resource loader delegate on; fetch callbacks hop onto it in order. That
/// confinement is what makes it safe to share, which the compiler can't see.
final class StreamLoader: @unchecked Sendable {
    static let scheme = "spiral-stream"

    let queue: DispatchQueue
    private let fetcher: any AudioFetching
    /// The most bytes one loading request is answered with, then it finishes
    /// early and AVFoundation asks again from there when it wants more. Nil
    /// answers all it asks for.
    private let maxChunk: Int64?
    private let onFailure: @Sendable (_ track: String, StreamFailure) -> Void

    private struct Entry {
        let request: any LoadingRequest
        let track: String
        let range: ByteRange
        var task: (any AudioFetchTask)?
        /// The next file offset expected in the body.
        var offset: Int64
    }

    private var entries: [Int: Entry] = [:]
    private var nextId = 0
    /// What a first answer said about each track, so later content
    /// information requests are answered without a round trip.
    private var info: [String: ContentInfo] = [:]
    /// Set by a host-wide failure or `invalidate()`: every request after it
    /// fails at once, without asking the host. A loader never retries.
    private var stopped: StreamFailure?

    init(
        fetcher: any AudioFetching,
        queue: DispatchQueue = DispatchQueue(label: "com.spiralpowered.music.stream"),
        maxChunk: Int64? = 1 << 20,
        onFailure: @escaping @Sendable (_ track: String, StreamFailure) -> Void
    ) {
        self.fetcher = fetcher
        self.queue = queue
        self.maxChunk = maxChunk
        self.onFailure = onFailure
    }

    static func url(track: String) -> URL {
        URL(string: "\(scheme)://track/\(PinnedAudioFetcher.pathSegment(track))")!
    }

    /// The track a stream URL names, or nil for any other URL.
    static func track(from url: URL?) -> String? {
        guard let url, url.scheme == scheme, url.host() == "track" else { return nil }
        let parts = url.pathComponents.filter { $0 != "/" }
        guard parts.count == 1, let track = parts.first, !track.isEmpty else { return nil }
        return track
    }

    /// The range to ask the host for. A request for content information only
    /// asks for two bytes: the answer's headers carry the type and length.
    static func range(for bytes: RequestedBytes?, maxChunk: Int64?) -> ByteRange {
        guard let bytes else { return ByteRange(start: 0, end: 1) }
        let start = max(bytes.currentOffset, bytes.requestedOffset)
        var end: Int64? = bytes.toEnd ? nil : bytes.requestedOffset + Int64(bytes.requestedLength) - 1
        if let maxChunk {
            end = min(end ?? .max, start + maxChunk - 1)
        }
        return ByteRange(start: start, end: end)
    }

    /// The type AVFoundation needs, from the host's `Content-Type`.
    static func uti(forMime mime: String?) -> String {
        switch mime?.lowercased() {
        case "audio/mp4", "audio/m4a", "audio/x-m4a", "audio/aac", "audio/aacp":
            AVFileType.m4a.rawValue
        case "audio/mpeg", "audio/mp3":
            AVFileType.mp3.rawValue
        case "audio/flac", "audio/x-flac":
            "org.xiph.flac"
        case "audio/wav", "audio/x-wav", "audio/wave":
            AVFileType.wav.rawValue
        case let mime?:
            UTType(mimeType: mime)?.identifier ?? UTType.audio.identifier
        case nil:
            UTType.audio.identifier
        }
    }

    // MARK: On `queue`

    /// Starts answering `request`. False for a URL that isn't a stream's.
    func start(_ request: any LoadingRequest) -> Bool {
        dispatchPrecondition(condition: .onQueue(queue))
        guard let track = Self.track(from: request.streamURL) else { return false }
        if let stopped {
            request.finishLoading(with: stopped)
            return true
        }
        let bytes = request.requestedBytes
        if let known = info[track], request.wantsContentInfo {
            request.fill(known)
            if bytes == nil {
                request.finishLoading()
                return true
            }
        }
        let range = Self.range(for: bytes, maxChunk: maxChunk)
        let id = nextId
        nextId += 1
        entries[id] = Entry(request: request, track: track, range: range, offset: range.start)
        // Every callback hops onto `queue`, in the order the fetch made them.
        let post: @Sendable (@escaping @Sendable (StreamLoader) -> Void) -> Void = { [weak self] work in
            guard let self else { return }
            queue.async { work(self) }
        }
        let task = fetcher.fetch(track: track, range: range, handlers: AudioFetchHandlers(
            head: { head in post { $0.received(id, head) } },
            data: { data in post { $0.received(id, data) } },
            done: { failure in post { $0.ended(id, failure) } }))
        // A fake fetcher may answer synchronously and finish the entry first.
        entries[id]?.task = task
        return true
    }

    func cancel(_ request: any LoadingRequest) {
        dispatchPrecondition(condition: .onQueue(queue))
        guard let id = entries.first(where: { $0.value.request === request })?.key else { return }
        entries.removeValue(forKey: id)?.task?.cancel()
    }

    /// Stops every request and refuses new ones: the player let go of this
    /// loader, or the host went away.
    func invalidate(_ failure: StreamFailure = .unreachable) {
        dispatchPrecondition(condition: .onQueue(queue))
        stop(failure)
    }

    private func received(_ id: Int, _ head: AudioHead) {
        guard let entry = live(id) else { return }
        if let failure = StreamFailure.from(status: head.status) {
            fail(id, entry, failure)
            return
        }
        // The body must start where we asked: a 200 is the whole file, so it
        // only answers a range from 0.
        guard head.firstByte == entry.range.start, head.status == 206 || entry.range.start == 0,
              let length = head.totalLength
        else {
            fail(id, entry, .badResponse(head.status))
            return
        }
        let known = ContentInfo(uti: Self.uti(forMime: head.mimeType), length: length)
        info[entry.track] = known
        if entry.request.wantsContentInfo { entry.request.fill(known) }
        if entry.request.requestedBytes == nil {
            entries.removeValue(forKey: id)?.task?.cancel()
            entry.request.finishLoading()
        }
    }

    private func received(_ id: Int, _ data: Data) {
        guard var entry = live(id) else { return }
        if let end = entry.range.end, entry.offset + Int64(data.count) > end + 1 {
            // More than asked for: answer what was asked, then stop.
            let wanted = Int(max(0, end + 1 - entry.offset))
            entry.request.respond(data.prefix(wanted))
            entries.removeValue(forKey: id)?.task?.cancel()
            entry.request.finishLoading()
            return
        }
        entry.request.respond(data)
        entry.offset += Int64(data.count)
        entries[id] = entry
    }

    private func ended(_ id: Int, _ failure: StreamFailure?) {
        guard let entry = live(id) else { return }
        if let failure {
            fail(id, entry, failure)
        } else {
            entries[id] = nil
            entry.request.finishLoading()
        }
    }

    /// The entry, if AVFoundation still wants its answer.
    private func live(_ id: Int) -> Entry? {
        guard let entry = entries[id] else { return nil }
        if entry.request.isCancelled || entry.request.isFinished {
            entries.removeValue(forKey: id)?.task?.cancel()
            return nil
        }
        return entry
    }

    private func fail(_ id: Int, _ entry: Entry, _ failure: StreamFailure) {
        entries.removeValue(forKey: id)?.task?.cancel()
        entry.request.finishLoading(with: failure)
        onFailure(entry.track, failure)
        if failure.isHostWide { stop(failure) }
    }

    private func stop(_ failure: StreamFailure) {
        if stopped == nil { stopped = failure }
        let open = entries.values
        entries.removeAll()
        for entry in open {
            entry.task?.cancel()
            if !entry.request.isCancelled, !entry.request.isFinished {
                entry.request.finishLoading(with: failure)
            }
        }
    }
}

/// The `AVAssetResourceLoaderDelegate` that hands requests to a `StreamLoader`.
/// AVFoundation calls it on the loader's queue.
final class StreamLoaderDelegate: NSObject, AVAssetResourceLoaderDelegate, Sendable {
    let loader: StreamLoader

    init(loader: StreamLoader) {
        self.loader = loader
    }

    func asset(track: String) -> AVURLAsset {
        let asset = AVURLAsset(url: StreamLoader.url(track: track))
        asset.resourceLoader.setDelegate(self, queue: loader.queue)
        return asset
    }

    func resourceLoader(
        _ resourceLoader: AVAssetResourceLoader,
        shouldWaitForLoadingOfRequestedResource loadingRequest: AVAssetResourceLoadingRequest
    ) -> Bool {
        loader.start(loadingRequest)
    }

    func resourceLoader(
        _ resourceLoader: AVAssetResourceLoader, didCancel loadingRequest: AVAssetResourceLoadingRequest
    ) {
        loader.cancel(loadingRequest)
    }
}

extension AVAssetResourceLoadingRequest: LoadingRequest {
    var streamURL: URL? { request.url }
    var wantsContentInfo: Bool { contentInformationRequest != nil }

    var requestedBytes: RequestedBytes? {
        dataRequest.map {
            RequestedBytes(
                requestedOffset: $0.requestedOffset, requestedLength: $0.requestedLength,
                currentOffset: $0.currentOffset, toEnd: $0.requestsAllDataToEndOfResource)
        }
    }

    func fill(_ info: ContentInfo) {
        guard let content = contentInformationRequest else { return }
        content.contentType = info.uti
        content.contentLength = info.length
        content.isByteRangeAccessSupported = true
    }

    func respond(_ data: Data) {
        dataRequest?.respond(with: data)
    }
}
