import Foundation
import SpiralCore

/// `PairResponse` in `libs/sync/src/pairing.rs`.
struct PairResponse: Decodable {
    let deviceId: String
    let token: String
    let libraryId: String
    let hostName: String

    enum CodingKeys: String, CodingKey {
        case deviceId = "device_id", token, libraryId = "library_id", hostName = "host_name"
    }
}

/// `PairClaimResponse` in `libs/sync/src/pairing.rs`: the 202 to a claim.
/// The attempt names it in the wait; the host nonce goes into the check code.
struct PairClaim: Equatable {
    let attempt: String
    let hostNonce: Data

    /// Both 32 bytes as base64url, or nil.
    static func from(body: Data) -> PairClaim? {
        struct Wire: Decodable {
            let attempt: String
            let hostNonce: String
            enum CodingKeys: String, CodingKey { case attempt, hostNonce = "host_nonce" }
        }
        guard let wire = try? JSONDecoder().decode(Wire.self, from: body),
              decode32(Substring(wire.attempt)) != nil,
              let hostNonce = decode32(Substring(wire.hostNonce))
        else { return nil }
        return PairClaim(attempt: wire.attempt, hostNonce: hostNonce)
    }
}

/// `HostState` in `libs/sync/src/protocol.rs`, the body of `GET /v1/sync/state`.
/// Only this small answer is decoded here; catalog bodies go to the replica as bytes.
struct SyncStateResponse: Decodable, Equatable {
    let libraryId: String
    let rev: UInt64
    let oldestRev: UInt64

    enum CodingKeys: String, CodingKey {
        case libraryId = "library_id", rev, oldestRev = "oldest_rev"
    }
}

/// `PairRefusedReason` in `libs/sync/src/pairing.rs`: why a pairing with the
/// right secret was refused (the 403 body's `reason`).
enum PairRefusedReason: Equatable {
    case declined
    case timedOut
    case windowClosed
    /// A second device used the same code while this one was waiting, so
    /// neither pairs.
    case contested
    /// Missing, or from a newer host.
    case unknown

    init(wire: String?) {
        switch wire {
        case "declined": self = .declined
        case "timed_out": self = .timedOut
        case "window_closed": self = .windowClosed
        case "contested": self = .contested
        default: self = .unknown
        }
    }

    /// The reason in a 403 body, `{ "error": ..., "reason": ... }`.
    static func from(body: Data) -> PairRefusedReason {
        struct Refused: Decodable { let reason: String? }
        return PairRefusedReason(wire: (try? JSONDecoder().decode(Refused.self, from: body))?.reason)
    }
}

/// `DeviceHello` in `libs/sync/src/pairing.rs`. This app keeps downloads,
/// so it always says so, with its storage and shape when iOS can tell.
struct DeviceHello: Encodable, Equatable {
    let deviceName: String
    let supportsDownloads = true
    let freeBytes: UInt64?
    var totalBytes = DownloadFolder.standard.totalBytes()
    var shape = DeviceShape.saved()
    /// The customization kinds and fonts this app renders.
    var capabilities = HelloCapabilities(Customization.capabilities)

    enum CodingKeys: String, CodingKey {
        case deviceName = "device_name", supportsDownloads = "supports_downloads", freeBytes = "free_bytes"
        case totalBytes = "total_bytes", shape, capabilities
    }
}

/// `capabilities` in the hello: `{ "kinds": { "theme": [1] }, "fonts": [...] }`.
struct HelloCapabilities: Encodable, Equatable {
    let kinds: [String: [UInt32]]
    let fonts: [String]

    init(_ capabilities: DeviceCapabilities) {
        kinds = capabilities.kinds
        fonts = capabilities.fonts
    }
}

enum HostError: Error {
    /// The request never got an answer: no route, refused, timed out, or the
    /// TLS key didn't match the pin.
    case unreachable(URLError)
    /// The host answered with this status and `{ "error": ... }` message.
    case status(Int, String)
    /// `POST /v1/pair` or `/v1/pair/wait` answered 403: the secret was
    /// right, but no pairing.
    case pairRefused(PairRefusedReason)
}

/// Talks to one host, trusting only the key with `pin`. Immutable, so tasks
/// may share it: the delegate locks its own state and `URLSession` is
/// thread-safe.
final class HostClient: Sendable {
    let delegate: PinningDelegate
    private let session: URLSession

    init(pin: Data) {
        delegate = PinningDelegate(pin: pin)
        let config = URLSessionConfiguration.ephemeral
        config.urlCache = nil
        config.httpCookieStorage = nil
        config.httpShouldSetCookies = false
        config.waitsForConnectivity = false
        // TLS 1.3 only: the host speaks nothing older, and there's no fallback.
        config.tlsMinimumSupportedProtocolVersion = .TLSv13
        config.tlsMaximumSupportedProtocolVersion = .TLSv13
        // The pairing request waits for the user: 60 s on the host, plus slack.
        config.timeoutIntervalForRequest = 100
        session = URLSession(configuration: config, delegate: delegate, delegateQueue: nil)
    }

    deinit {
        session.invalidateAndCancel()
    }

    static func baseURL(host: String, port: UInt16) -> URL {
        let authority = host.contains(":") ? "[\(host)]" : host
        return URL(string: "https://\(authority):\(port)")!
    }

    /// One request. A pinned handshake that succeeds always yields a status.
    func send(
        _ method: String,
        _ path: String,
        to base: URL,
        token: String? = nil,
        json: [String: String]? = nil,
        timeout: TimeInterval
    ) async throws -> (Int, Data) {
        let (response, data) = try await request(
            method, path, to: base, token: token, json: json, timeout: timeout)
        return (response.statusCode, data)
    }

    /// One request, with the response's headers. Task cancellation cancels it
    /// (it then throws `HostError.unreachable` with `URLError.cancelled`).
    func request(
        _ method: String,
        _ path: String,
        query: [URLQueryItem] = [],
        to base: URL,
        token: String? = nil,
        json: [String: String]? = nil,
        body: Data? = nil,
        headers: [String: String] = [:],
        timeout: TimeInterval
    ) async throws -> (HTTPURLResponse, Data) {
        var url = base.appending(path: path)
        if !query.isEmpty { url.append(queryItems: query) }
        var request = URLRequest(url: url)
        request.httpMethod = method
        request.timeoutInterval = timeout
        if let token {
            request.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization")
        }
        if let json {
            request.setValue("application/json", forHTTPHeaderField: "Content-Type")
            request.httpBody = try JSONSerialization.data(withJSONObject: json)
        } else if let body {
            request.setValue("application/json", forHTTPHeaderField: "Content-Type")
            request.httpBody = body
        }
        for (name, value) in headers { request.setValue(value, forHTTPHeaderField: name) }
        do {
            let (data, response) = try await session.data(for: request)
            return (response as! HTTPURLResponse, data)
        } catch let error as URLError {
            throw HostError.unreachable(error)
        }
    }

    /// Starts a GET whose response and body go to `delegate` as they arrive,
    /// for audio, which is never held whole. It shares this client's session,
    /// so the pin check, TLS 1.3 and connection reuse are the same as for every
    /// other request. The caller cancels the returned task to stop it.
    func stream(
        _ path: String,
        to base: URL,
        token: String,
        headers: [String: String] = [:],
        timeout: TimeInterval,
        delegate: any URLSessionDataDelegate
    ) -> URLSessionDataTask {
        var request = URLRequest(url: base.appending(path: path))
        request.httpMethod = "GET"
        request.timeoutInterval = timeout
        request.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization")
        for (name, value) in headers { request.setValue(value, forHTTPHeaderField: name) }
        let task = session.dataTask(with: request)
        // A task delegate gets this task's response and data; the session's
        // delegate still answers the server trust challenge.
        task.delegate = delegate
        task.resume()
        return task
    }

    /// Opens a WebSocket on this client's session, so under the same pin. The
    /// caller cancels the returned task to stop it.
    func webSocket(_ path: String, to base: URL, token: String) -> URLSessionWebSocketTask {
        var url = URLComponents(url: base.appending(path: path), resolvingAgainstBaseURL: false)!
        url.scheme = "wss"
        var request = URLRequest(url: url.url!)
        request.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization")
        let task = session.webSocketTask(with: request)
        // The host sends only small notices.
        task.maximumMessageSize = 64 * 1024
        task.resume()
        return task
    }

    /// A short request that proves the pinned handshake works at `base`.
    /// Without a token the host answers 401; any answer is reachable.
    func probe(_ base: URL, token: String? = nil) async throws -> Int {
        try await send("GET", "/v1/sync/state", to: base, token: token, timeout: 4).0
    }

    /// `POST /v1/pair`, step 1: claims the code. The 202 carries the host's
    /// nonce, without which the check code can't be worked out, and the
    /// attempt to wait on. The computer asks "Pair <name>?" from now on.
    func claim(
        _ base: URL, secret: Data, deviceName: String, nonce: Data, installId: String?
    ) async throws -> PairClaim {
        var json = ["secret": base64url(secret), "device_name": deviceName, "nonce": base64url(nonce)]
        json["install_id"] = installId
        let (status, body) = try await send("POST", "/v1/pair", to: base, json: json, timeout: 10)
        if status == 403 { throw HostError.pairRefused(PairRefusedReason.from(body: body)) }
        guard status == 202 else { throw HostError.status(status, Self.message(body)) }
        guard let claim = PairClaim.from(body: body) else {
            throw HostError.status(status, "the claim had no attempt or host nonce")
        }
        return claim
    }

    /// `POST /v1/pair/wait`, step 2: waits for the answer on the computer,
    /// up to its 60 s. Sent at once after the claim, or the host gives up.
    func wait(_ base: URL, secret: Data, attempt: String) async throws -> PairResponse {
        let json = ["secret": base64url(secret), "attempt": attempt]
        let (status, body) = try await send("POST", "/v1/pair/wait", to: base, json: json, timeout: 100)
        if status == 403 { throw HostError.pairRefused(PairRefusedReason.from(body: body)) }
        guard status == 200 else { throw HostError.status(status, Self.message(body)) }
        return try JSONDecoder().decode(PairResponse.self, from: body)
    }

    /// `PUT /v1/devices/self`: tells the host this device's name now, as it
    /// does each time it connects, that it can keep downloads and how much
    /// room it has for them. 204 once taken.
    func hello(_ base: URL, token: String, deviceName: String, freeBytes: UInt64?) async throws -> Int {
        let body = try JSONEncoder().encode(DeviceHello(deviceName: deviceName, freeBytes: freeBytes))
        return try await request(
            "PUT", "/v1/devices/self", to: base, token: token, body: body, timeout: 10
        ).0.statusCode
    }

    /// `POST /v1/devices/self/reconnect`: shows the host the secret of the
    /// code this device scanned to find it again. 204 closes that code; 410
    /// when it isn't open any more. Nothing is paired either way.
    func reconnect(_ base: URL, token: String, secret: Data) async throws -> Int {
        try await send(
            "POST", "/v1/devices/self/reconnect", to: base, token: token,
            json: ["secret": base64url(secret)], timeout: 10
        ).0
    }

    /// `DELETE /v1/devices/self`: the host removes this device, the one the
    /// token belongs to. 204 once removed; 401 if it was removed already.
    func unpairSelf(_ base: URL, token: String) async throws -> Int {
        try await send("DELETE", "/v1/devices/self", to: base, token: token, timeout: 10).0
    }

    func syncState(_ base: URL, token: String, timeout: TimeInterval = 10) async throws -> SyncStateResponse {
        let (status, body) = try await send("GET", "/v1/sync/state", to: base, token: token, timeout: timeout)
        guard status == 200 else { throw HostError.status(status, Self.message(body)) }
        return try JSONDecoder().decode(SyncStateResponse.self, from: body)
    }

    static func message(_ body: Data) -> String {
        struct ErrorBody: Decodable { let error: String }
        return (try? JSONDecoder().decode(ErrorBody.self, from: body).error)
            ?? String(decoding: body.prefix(200), as: UTF8.self)
    }
}
