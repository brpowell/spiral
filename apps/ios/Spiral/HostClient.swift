import Foundation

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

/// `HostState` in `libs/sync/src/protocol.rs`.
struct HostState: Decodable {
    let libraryId: String
    let rev: Int64
    let oldestRev: Int64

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
    /// Missing, or from a newer host.
    case unknown

    init(wire: String?) {
        switch wire {
        case "declined": self = .declined
        case "timed_out": self = .timedOut
        case "window_closed": self = .windowClosed
        default: self = .unknown
        }
    }

    /// The reason in a 403 body, `{ "error": ..., "reason": ... }`.
    static func from(body: Data) -> PairRefusedReason {
        struct Refused: Decodable { let reason: String? }
        return PairRefusedReason(wire: (try? JSONDecoder().decode(Refused.self, from: body))?.reason)
    }
}

enum HostError: Error {
    /// The request never got an answer: no route, refused, timed out, or the
    /// TLS key didn't match the pin.
    case unreachable(URLError)
    /// The host answered with this status and `{ "error": ... }` message.
    case status(Int, String)
    /// `POST /v1/pair` answered 403: the secret was right, but no pairing.
    case pairRefused(PairRefusedReason)
}

/// Talks to one host, trusting only the key with `pin`.
final class HostClient {
    let delegate: PinningDelegate
    private let session: URLSession

    init(pin: Data) {
        delegate = PinningDelegate(pin: pin)
        let config = URLSessionConfiguration.ephemeral
        config.urlCache = nil
        config.httpCookieStorage = nil
        config.httpShouldSetCookies = false
        config.waitsForConnectivity = false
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
        var request = URLRequest(url: base.appending(path: path))
        request.httpMethod = method
        request.timeoutInterval = timeout
        if let token {
            request.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization")
        }
        if let json {
            request.setValue("application/json", forHTTPHeaderField: "Content-Type")
            request.httpBody = try JSONSerialization.data(withJSONObject: json)
        }
        do {
            let (data, response) = try await session.data(for: request)
            return ((response as! HTTPURLResponse).statusCode, data)
        } catch let error as URLError {
            throw HostError.unreachable(error)
        }
    }

    /// A short request that proves the pinned handshake works at `base`.
    /// Without a token the host answers 401; any answer is reachable.
    func probe(_ base: URL, token: String? = nil) async throws -> Int {
        try await send("GET", "/v1/sync/state", to: base, token: token, timeout: 4).0
    }

    func pair(
        _ base: URL, secret: Data, deviceName: String, nonce: Data, installId: String?
    ) async throws -> PairResponse {
        var json = ["secret": base64url(secret), "device_name": deviceName, "nonce": base64url(nonce)]
        json["install_id"] = installId
        let (status, body) = try await send("POST", "/v1/pair", to: base, json: json, timeout: 100)
        if status == 403 { throw HostError.pairRefused(PairRefusedReason.from(body: body)) }
        guard status == 200 else { throw HostError.status(status, Self.message(body)) }
        return try JSONDecoder().decode(PairResponse.self, from: body)
    }

    /// `PUT /v1/devices/self`: tells the host this device's name now, as it
    /// does each time it connects. 204 once taken.
    func hello(_ base: URL, token: String, deviceName: String) async throws -> Int {
        try await send(
            "PUT", "/v1/devices/self", to: base, token: token,
            json: ["device_name": deviceName], timeout: 10
        ).0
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

    func syncState(_ base: URL, token: String, timeout: TimeInterval = 10) async throws -> HostState {
        let (status, body) = try await send("GET", "/v1/sync/state", to: base, token: token, timeout: timeout)
        guard status == 200 else { throw HostError.status(status, Self.message(body)) }
        return try JSONDecoder().decode(HostState.self, from: body)
    }

    static func message(_ body: Data) -> String {
        struct ErrorBody: Decodable { let error: String }
        return (try? JSONDecoder().decode(ErrorBody.self, from: body).error)
            ?? String(decoding: body.prefix(200), as: UTF8.self)
    }
}
