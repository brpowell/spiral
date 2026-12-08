import Foundation
import SpiralCore

/// Why a request to the paired host failed, as sync and artwork see it.
enum TransportError: Error, Equatable {
    /// No answer at any saved address: no route, refused, timed out, or a key
    /// other than the pinned one.
    case unreachable(String)
    /// 401 or 403: the host no longer accepts this device's token.
    case unauthorized
    /// 429, or 503 `busy`: try again after this many seconds.
    case busy(retryAfter: TimeInterval)
    /// Any other answer than the one asked for.
    case status(Int, String)
    /// The request was cancelled (a cell scrolled away, the host was forgotten).
    case cancelled
}

/// What the sync engine needs from the host. Bodies stay bytes: the replica
/// reads them, Swift never decodes the catalog.
protocol SyncTransport: Sendable {
    /// `GET /v1/sync/state`.
    func syncState() async throws(TransportError) -> HostState
    /// `GET /v1/sync/snapshot`.
    func snapshot() async throws(TransportError) -> Data
    /// `GET /v1/sync/changes?library_id=&since=`.
    func changes(libraryId: String, since: UInt64) async throws(TransportError) -> Data
}

/// What artwork needs from the host.
protocol ArtworkTransport: Sendable {
    /// `GET /v1/artwork/{hash}?max=N`.
    func artwork(hash: String, max: Int) async throws(TransportError) -> Data
}

/// The paired host over pinned TLS with this device's bearer token. Tries the
/// saved addresses in order and keeps the first that answers, as
/// `libs/host-api/README.md` › Reconnecting describes. One `URLSession` for
/// everything, so sync and artwork share connections (HTTP/2) and stay within
/// the host's per-device connection limit.
actor HostTransport: SyncTransport, ArtworkTransport {
    private var host: SavedHost
    private var client: HostClient
    /// The address that last answered.
    private var base: URL?

    init(host: SavedHost) {
        self.host = host
        client = HostClient(pin: host.addresses.pin)
    }

    /// New addresses or a new token for the same host (a reconnect). A new pin
    /// is a new host: the app makes a new transport for it instead.
    func update(_ host: SavedHost) {
        if host.addresses.pin != self.host.addresses.pin {
            client = HostClient(pin: host.addresses.pin)
        }
        if host.addresses != self.host.addresses { base = nil }
        self.host = host
    }

    func syncState() async throws(TransportError) -> HostState {
        let body = try await get("/v1/sync/state", timeout: 10)
        guard let state = try? JSONDecoder().decode(SyncStateResponse.self, from: body) else {
            throw .status(200, String(localized: "The computer sent a sync state this app can't read."))
        }
        return HostState(libraryId: state.libraryId, rev: state.rev, oldestRev: state.oldestRev)
    }

    func snapshot() async throws(TransportError) -> Data {
        // The timeout is between packets, not for the whole body.
        try await get("/v1/sync/snapshot", timeout: 60)
    }

    func changes(libraryId: String, since: UInt64) async throws(TransportError) -> Data {
        try await get(
            "/v1/sync/changes",
            query: [URLQueryItem(name: "library_id", value: libraryId),
                    URLQueryItem(name: "since", value: String(since))],
            timeout: 30)
    }

    /// What playback needs to stream from the host: the pinned client, the
    /// address that answers and the token. Finds an answering address first
    /// (with a sync state request) if none has answered yet.
    func audioEndpoint() async throws(TransportError) -> AudioEndpoint {
        if base == nil { _ = try await syncState() }
        guard let base else { throw .unreachable(Failure.noAddresses.message) }
        return AudioEndpoint(client: client, base: base, token: host.token)
    }

    func artwork(hash: String, max: Int) async throws(TransportError) -> Data {
        try await get("/v1/artwork/\(hash)", query: [URLQueryItem(name: "max", value: String(max))], timeout: 20)
    }

    /// A GET at the address that last answered, else at each saved address in
    /// turn. Only a request that never got an answer moves on to the next one.
    private func get(_ path: String, query: [URLQueryItem] = [], timeout: TimeInterval) async throws(TransportError) -> Data {
        let saved = host.addresses.hosts.map { HostClient.baseURL(host: $0, port: host.addresses.port) }
        let candidates = base.map { last in [last] + saved.filter { $0 != last } } ?? saved
        var failure = Failure.noAddresses
        for url in candidates {
            // A fresh address gets a short timeout so a dead one doesn't hold up the next.
            let wait = url == base ? timeout : min(timeout, 6)
            let otherKeysBefore = client.delegate.otherKeys
            do {
                let (response, data) = try await client.request(
                    "GET", path, query: query, to: url, token: host.token, timeout: wait)
                base = url
                return try Self.check(response, data)
            } catch let error as TransportError {
                throw error
            } catch HostError.unreachable(let error) {
                if url == base { base = nil }
                switch Self.classify(
                    error, otherKey: client.delegate.otherKeys > otherKeysBefore, cancelled: Task.isCancelled) {
                case .cancelled:
                    throw .cancelled
                case .tryNext(let reason):
                    // A different key outranks "no answer" from another address.
                    if case .otherKey = failure {} else { failure = reason }
                }
            } catch {
                if case .otherKey = failure {} else { failure = .noAnswer(error.localizedDescription) }
            }
        }
        throw .unreachable(failure.message)
    }

    /// Why no saved address answered.
    enum Failure: Equatable {
        case noAddresses
        case noAnswer(String)
        /// Something answered with a key other than the pinned one: another
        /// device on an old address, or someone in the middle.
        case otherKey

        var message: String {
            switch self {
            case .noAddresses: String(localized: "There are no saved addresses for this computer.")
            case .noAnswer(let message): String(localized: "\(message) Check that both are on the same network.")
            case .otherKey: String(localized: "Something answered with a different key than the paired computer's.")
            }
        }
    }

    enum Attempt: Equatable {
        case cancelled
        case tryNext(Failure)
    }

    /// What a failed request means. A refused key also surfaces as
    /// `URLError.cancelled` (the pinning delegate cancels the challenge), so
    /// that code means a cancel only when the task itself was cancelled.
    static func classify(_ error: URLError, otherKey: Bool, cancelled: Bool) -> Attempt {
        if cancelled { return .cancelled }
        if otherKey { return .tryNext(.otherKey) }
        return .tryNext(.noAnswer(error.localizedDescription))
    }

    /// The body of a 200, else the error its status means.
    static func check(_ response: HTTPURLResponse, _ data: Data) throws(TransportError) -> Data {
        switch response.statusCode {
        case 200:
            return data
        case 401, 403:
            throw .unauthorized
        case 429, 503:
            throw .busy(retryAfter: retryAfter(response.value(forHTTPHeaderField: "Retry-After")))
        case let status:
            throw .status(status, HostClient.message(data))
        }
    }

    /// `Retry-After` in seconds (the host sends seconds), kept between 1 s and
    /// 5 min. A missing or unreadable value waits 5 s.
    static func retryAfter(_ value: String?) -> TimeInterval {
        guard let value, let seconds = Int(value.trimmingCharacters(in: .whitespaces)) else { return 5 }
        return TimeInterval(min(max(seconds, 1), 300))
    }
}

/// One host address to stream audio from, with the client that pins its key.
struct AudioEndpoint: Sendable {
    let client: HostClient
    let base: URL
    let token: String
}
