import Foundation

/// A byte range of a track's audio file, as a `Range` header asks for it.
struct ByteRange: Equatable, Sendable {
    let start: Int64
    /// The last byte, inclusive; nil for "to the end of the file".
    let end: Int64?

    var header: String {
        end.map { "bytes=\(start)-\($0)" } ?? "bytes=\(start)-"
    }
}

/// The status line and headers of an audio response that matter to the player.
struct AudioHead: Equatable, Sendable {
    let status: Int
    /// `Content-Type` as the host sent it, without parameters.
    let mimeType: String?
    /// The first byte of the body within the file: from `Content-Range` (206),
    /// else 0.
    let firstByte: Int64
    /// The file's full length: from `Content-Range` (206) or `Content-Length` (200).
    let totalLength: Int64?

    init(status: Int, mimeType: String?, contentRange: String?, contentLength: Int64?) {
        self.status = status
        self.mimeType = mimeType
        let parsed = contentRange.flatMap(Self.parse(contentRange:))
        firstByte = parsed?.first ?? 0
        if let parsed {
            totalLength = parsed.total
        } else if status == 200 {
            totalLength = contentLength.flatMap { $0 >= 0 ? $0 : nil }
        } else {
            totalLength = nil
        }
    }

    /// `bytes a-b/total` as (a, total); total is nil for `*`.
    static func parse(contentRange: String) -> (first: Int64, total: Int64?)? {
        let value = contentRange.trimmingCharacters(in: .whitespaces)
        guard value.hasPrefix("bytes "), let slash = value.lastIndex(of: "/"),
              let dash = value.firstIndex(of: "-"), dash < slash
        else { return nil }
        let first = value[value.index(value.startIndex, offsetBy: 6)..<dash]
        guard let start = Int64(first.trimmingCharacters(in: .whitespaces)) else { return nil }
        return (start, Int64(value[value.index(after: slash)...]))
    }
}

/// Why streaming a track stopped. `isHostWide` failures mean nothing more can
/// be played from this host until the user acts, so the player stops.
enum StreamFailure: Error, Equatable, Sendable {
    /// No answer: no route, refused, timed out, or the connection dropped.
    case unreachable
    /// The host presented a key other than the pinned one.
    case otherKey
    /// 401 or 403: the host no longer accepts this device's token.
    case unauthorized
    /// 429 or 503: the host is serving too many streams.
    case busy
    /// 404: the host has no file for this track.
    case notFound
    /// Any other status, or a response that doesn't answer the range asked for.
    case badResponse(Int)

    var isHostWide: Bool {
        switch self {
        case .unreachable, .otherKey, .unauthorized: true
        case .busy, .notFound, .badResponse: false
        }
    }

    /// The failure an audio response's status means, or nil for one to read.
    static func from(status: Int) -> StreamFailure? {
        switch status {
        case 200, 206: nil
        case 401, 403: .unauthorized
        case 404: .notFound
        case 429, 503: .busy
        default: .badResponse(status)
        }
    }

    /// What a request that never got (or lost) its answer means. A refused key
    /// surfaces as `URLError.cancelled` (the pinning delegate cancels the
    /// challenge), so that code with no other key seen is a cancel by us: nil.
    static func from(_ error: URLError, otherKey: Bool) -> StreamFailure? {
        if otherKey { return .otherKey }
        if error.code == .cancelled { return nil }
        return .unreachable
    }
}

/// What a fetch reports, in order, on one serial queue: the head once, the
/// body in chunks, then done once (nil when the body ended, or the failure).
/// A cancelled fetch may stop reporting at any point.
struct AudioFetchHandlers: Sendable {
    var head: @Sendable (AudioHead) -> Void
    var data: @Sendable (Data) -> Void
    var done: @Sendable (StreamFailure?) -> Void
}

protocol AudioFetchTask: Sendable {
    func cancel()
}

/// Ranged reads of a track's audio from the host.
protocol AudioFetching: Sendable {
    func fetch(track: String, range: ByteRange, handlers: AudioFetchHandlers) -> any AudioFetchTask
}

/// `GET /v1/tracks/{id}/audio` with a `Range`, over the app's pinned
/// `HostClient` (TLS 1.3 only, the leaf key's SPKI pin, the bearer token). No
/// retries and no fallback: a failure is reported once and the caller decides.
struct PinnedAudioFetcher: AudioFetching {
    let endpoint: AudioEndpoint

    /// Between packets, not for the whole body.
    static let timeout: TimeInterval = 20

    func fetch(track: String, range: ByteRange, handlers: AudioFetchHandlers) -> any AudioFetchTask {
        let delegate = AudioTaskDelegate(handlers: handlers, pinning: endpoint.client.delegate)
        let path = "/v1/tracks/\(Self.pathSegment(track))/audio"
        return endpoint.client.stream(
            path, to: endpoint.base, token: endpoint.token,
            headers: ["Range": range.header], timeout: Self.timeout, delegate: delegate)
    }

    /// Track ids are UUIDs from the replica; anything else is escaped so it
    /// stays one path segment.
    static func pathSegment(_ track: String) -> String {
        track.addingPercentEncoding(withAllowedCharacters: segmentCharacters) ?? ""
    }

    private static let segmentCharacters = CharacterSet(
        charactersIn: "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-")
}

extension URLSessionDataTask: AudioFetchTask {}

/// One audio request's delegate: passes its response on as it arrives. Its
/// state is set once at init, so it can be shared with the session's queue.
private final class AudioTaskDelegate: NSObject, URLSessionDataDelegate, Sendable {
    private let handlers: AudioFetchHandlers
    private let pinning: PinningDelegate
    private let otherKeysBefore: Int

    init(handlers: AudioFetchHandlers, pinning: PinningDelegate) {
        self.handlers = handlers
        self.pinning = pinning
        otherKeysBefore = pinning.otherKeys
    }

    func urlSession(
        _ session: URLSession, dataTask: URLSessionDataTask, didReceive response: URLResponse
    ) async -> URLSession.ResponseDisposition {
        guard let http = response as? HTTPURLResponse else { return .cancel }
        handlers.head(AudioHead(
            status: http.statusCode,
            mimeType: http.mimeType,
            contentRange: http.value(forHTTPHeaderField: "Content-Range"),
            contentLength: http.expectedContentLength))
        return .allow
    }

    func urlSession(_ session: URLSession, dataTask: URLSessionDataTask, didReceive data: Data) {
        handlers.data(data)
    }

    func urlSession(_ session: URLSession, task: URLSessionTask, didCompleteWithError error: (any Error)?) {
        guard let error else {
            handlers.done(nil)
            return
        }
        let urlError = error as? URLError ?? URLError(.unknown)
        guard let failure = StreamFailure.from(urlError, otherKey: pinning.otherKeys > otherKeysBefore) else {
            // Cancelled by the loader: nobody is waiting for an answer.
            return
        }
        handlers.done(failure)
    }
}
