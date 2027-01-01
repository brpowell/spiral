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
    /// `PUT /v1/devices/self/sync`: this device holds the library up to
    /// `cursor`, so the host can show when it last synced.
    func synced(_ cursor: SyncCursor) async throws(TransportError)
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
actor HostTransport: SyncTransport, ListenTransport, ArtworkTransport, DownloadHost, CustomizationHost {
    private var host: SavedHost
    private var client: HostClient
    /// The address that last answered.
    private var last = LastAnswered()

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
        if host.addresses != self.host.addresses { last.reset() }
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

    func synced(_ cursor: SyncCursor) async throws(TransportError) {
        struct Body: Encodable {
            let library_id: String
            let rev: UInt64
        }
        let body = try? JSONEncoder().encode(Body(library_id: cursor.libraryId, rev: cursor.rev))
        _ = try await send("PUT", "/v1/devices/self/sync", body: body, timeout: 10)
    }

    func sendListens(_ body: Data) async throws(TransportError) -> Data {
        try await send("POST", "/v1/listens", body: body, timeout: 20)
    }

    func listens(from place: ListensPlace) async throws(TransportError) -> Data {
        var query = [URLQueryItem(name: "after", value: String(place.after))]
        if let epoch = place.epoch { query.append(URLQueryItem(name: "epoch", value: epoch)) }
        if let last = place.last { query.append(URLQueryItem(name: "last", value: last)) }
        return try await get("/v1/listens", query: query, timeout: 20)
    }

    /// What playback needs to stream from the host: the pinned client, the
    /// address that answers and the token. Finds an answering address first
    /// (with a sync state request) if none has answered yet, or since a
    /// stream lost the last one.
    func audioEndpoint() async throws(TransportError) -> AudioEndpoint {
        if last.url == nil { _ = try await syncState() }
        guard let base = last.url else { throw .unreachable(Failure.noAddresses.message) }
        return AudioEndpoint(client: client, base: base, token: host.token)
    }

    /// A stream at `base` lost the host: the next request tries every saved
    /// address again. Does nothing if another address has answered since.
    func forget(base: URL) {
        last.failed(base)
    }

    func artwork(hash: String, max: Int) async throws(TransportError) -> Data {
        try await get("/v1/artwork/\(hash)", query: [URLQueryItem(name: "max", value: String(max))], timeout: 20)
    }

    /// Opens the live channel, at the address that last answered, else at each
    /// saved address in turn.
    func openLive() async throws(TransportError) -> any LiveSocket {
        let token = host.token
        let answer = try await reach(timeout: 10) { client, base, wait in
            try await client.openLive(at: base, token: token, timeout: wait)
        }
        switch answer {
        case .open(let socket): return socket
        case .refused(let response):
            _ = try Self.check(response, Data())
            // A 200 isn't a WebSocket either.
            throw .status(response.statusCode, "")
        }
    }

    // MARK: Downloads

    func hello(deviceName: String, freeBytes: UInt64?) async throws(TransportError) {
        let body = try? JSONEncoder().encode(DeviceHello(deviceName: deviceName, freeBytes: freeBytes))
        _ = try await send("PUT", "/v1/devices/self", body: body, timeout: 10)
    }

    func downloadPlan(ifNoneMatch etag: String?) async throws(TransportError) -> PlanAnswer? {
        let (response, data) = try await exchange(
            "GET", "/v1/devices/self/downloads/plan",
            headers: etag.map { ["If-None-Match": $0] } ?? [:], timeout: 10)
        if response.statusCode == 304 { return nil }
        return PlanAnswer(body: try Self.check(response, data), etag: response.value(forHTTPHeaderField: "ETag"))
    }

    func patchDownloadPlan(_ body: Data) async throws(TransportError) -> PlanAnswer {
        let (response, data) = try await exchange("PATCH", "/v1/devices/self/downloads/plan", body: body, timeout: 10)
        return PlanAnswer(body: try Self.check(response, data), etag: response.value(forHTTPHeaderField: "ETag"))
    }

    func reportHeld(_ body: Data) async throws(TransportError) -> Data {
        try await send("PUT", "/v1/devices/self/downloads", body: body, timeout: 30)
    }

    // MARK: Customization

    func customization(ifNoneMatch etag: String?) async throws(TransportError) -> (body: Data, etag: String?)? {
        let (response, data) = try await exchange(
            "GET", "/v1/customization", headers: etag.map { ["If-None-Match": $0] } ?? [:], timeout: 10)
        if response.statusCode == 304 { return nil }
        return (try Self.check(response, data), response.value(forHTTPHeaderField: "ETag"))
    }

    func reportCustomization(_ body: Data) async throws(TransportError) {
        _ = try await send("PUT", "/v1/devices/self/customization/status", body: body, timeout: 10)
    }

    func customizationFile(sha256: String) async throws(TransportError) -> Data {
        try await get("/v1/files/\(sha256)", timeout: 60)
    }

    func downloadEndpoint() async throws(TransportError) -> (base: URL, token: String) {
        let endpoint = try await audioEndpoint()
        return (endpoint.base, endpoint.token)
    }

    /// A GET at the address that last answered, else at each saved address in
    /// turn. Only a request that never got an answer moves on to the next one.
    private func get(_ path: String, query: [URLQueryItem] = [], timeout: TimeInterval) async throws(TransportError) -> Data {
        try await send("GET", path, query: query, timeout: timeout)
    }

    /// Like `get`, for any method, with an optional JSON body.
    private func send(
        _ method: String, _ path: String, query: [URLQueryItem] = [], body: Data? = nil, timeout: TimeInterval
    ) async throws(TransportError) -> Data {
        let (response, data) = try await exchange(method, path, query: query, body: body, timeout: timeout)
        return try Self.check(response, data)
    }

    /// One request at the address that last answered, else at each saved
    /// address in turn, with the answer unchecked.
    private func exchange(
        _ method: String, _ path: String, query: [URLQueryItem] = [], body: Data? = nil,
        headers: [String: String] = [:], timeout: TimeInterval
    ) async throws(TransportError) -> (HTTPURLResponse, Data) {
        let token = host.token
        return try await reach(timeout: timeout) { client, base, wait in
            try await client.request(
                method, path, query: query, to: base, token: token, body: body, headers: headers, timeout: wait)
        }
    }

    /// Makes one attempt at the address that last answered, else at each saved
    /// address in turn, each with its timeout, until one gets an answer.
    private func reach<Answer>(
        timeout: TimeInterval,
        _ attempt: (_ client: HostClient, _ base: URL, _ timeout: TimeInterval) async throws -> Answer
    ) async throws(TransportError) -> Answer {
        let saved = host.addresses.hosts.map { HostClient.baseURL(host: $0, port: host.addresses.port) }
        let candidates = last.candidates(saved)
        var failure = Failure.noAddresses
        for url in candidates {
            // A fresh address gets a short timeout so a dead one doesn't hold up the next.
            let wait = url == last.url ? timeout : min(timeout, 6)
            let otherKeysBefore = client.delegate.otherKeys
            do {
                let answer = try await attempt(client, url, wait)
                last.answered(url)
                return answer
            } catch HostError.unreachable(let error) {
                last.failed(url)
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

    /// The body of a 200 (or a 204's empty one), else the error its status means.
    static func check(_ response: HTTPURLResponse, _ data: Data) throws(TransportError) -> Data {
        switch response.statusCode {
        case 200, 204:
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

/// The saved address that last answered, tried first next time. Forgotten
/// when a request to it gets no answer, so the next one tries them all.
struct LastAnswered: Equatable {
    private(set) var url: URL?

    mutating func answered(_ url: URL) {
        self.url = url
    }

    /// `url` got no answer. Only forgets it if it's still the one remembered.
    mutating func failed(_ url: URL) {
        if self.url == url { self.url = nil }
    }

    mutating func reset() {
        url = nil
    }

    /// The order to try `saved` in: the last to answer first.
    func candidates(_ saved: [URL]) -> [URL] {
        url.map { last in [last] + saved.filter { $0 != last } } ?? saved
    }
}

/// One host address to stream audio from, with the client that pins its key.
struct AudioEndpoint: Sendable {
    let client: HostClient
    let base: URL
    let token: String
}
