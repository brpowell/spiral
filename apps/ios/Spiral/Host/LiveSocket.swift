import Foundation

/// The live channel to the host (`GET /v1/devices/self/live`): a WebSocket
/// that shows this phone as connected there while it's open.
protocol LiveSocket: AnyObject, Sendable {
    /// The host's next notice, or nil once the channel has closed or broken,
    /// whoever did it.
    func next() async -> HostNotice?
    /// Whether the host answers a ping in time.
    func ping(within timeout: Duration) async -> Bool
    /// Tells the host something. Lost if the channel has ended.
    func send(_ message: LiveMessage) async
    /// Says goodbye, so the host knows at once, and returns when the channel
    /// has closed.
    func close() async
}

/// Messages to the host on the live channel: `DeviceMessage` in
/// `libs/sync/src/live.rs`.
enum LiveMessage: Encodable, Equatable {
    /// Which of the host's messages this app wants: all it knows.
    case subscribe
    /// How far along a sync is, 0 to 100, or nil once it's done.
    case sync(percent: Int?)

    private enum Key: CodingKey {
        case v, type, types, percent
    }

    func encode(to encoder: any Encoder) throws {
        var message = encoder.container(keyedBy: Key.self)
        try message.encode(1, forKey: .v)
        switch self {
        case .subscribe:
            try message.encode("subscribe", forKey: .type)
            try message.encode(HostNotice.allCases.map(\.rawValue), forKey: .types)
        case .sync(let percent):
            try message.encode("sync", forKey: .type)
            try message.encode(percent, forKey: .percent)
        }
    }
}

/// What the host says on the live channel: `HostMessage` in
/// `libs/sync/src/live.rs`.
enum HostNotice: String, CaseIterable, Sendable {
    /// This phone's downloads were changed on the host.
    case planChanged = "plan_changed"
    /// What the host shows this phone (its theme) changed.
    case customizationChanged = "customization_changed"

    /// Nil for a message this app doesn't know.
    init?(text: String) {
        struct Message: Decodable {
            let v: Int
            let type: String
        }
        guard let message = try? JSONDecoder().decode(Message.self, from: Data(text.utf8)),
              message.v == 1
        else { return nil }
        self.init(rawValue: message.type)
    }
}

/// What became of opening a live channel at an address that answered.
enum LiveAnswer {
    case open(any LiveSocket)
    /// The host answered, but not with a WebSocket.
    case refused(HTTPURLResponse)
}

/// A live channel on a `HostClient`'s session, so under its pin and TLS.
final class HostSocket: LiveSocket {
    /// Keeps the session alive: it cancels its tasks when it goes.
    private let client: HostClient
    private let task: URLSessionWebSocketTask

    fileprivate init(client: HostClient, task: URLSessionWebSocketTask) {
        self.client = client
        self.task = task
    }

    func next() async -> HostNotice? {
        while let message = try? await task.receive() {
            if case .string(let text) = message, let notice = HostNotice(text: text) { return notice }
        }
        return nil
    }

    func ping(within timeout: Duration) async -> Bool {
        await pingError(within: timeout) == nil
    }

    /// Nil once the host has answered, or why it hasn't.
    fileprivate func pingError(within timeout: Duration) async -> (any Error)? {
        await withCheckedContinuation { continuation in
            // The handler may come late, twice or never.
            let once = Once { continuation.resume(returning: $0) }
            let timer = Task {
                try await Task.sleep(for: timeout)
                once(URLError(.timedOut))
            }
            task.sendPing { error in
                timer.cancel()
                once(error)
            }
        }
    }

    fileprivate func cancel() {
        task.cancel()
    }

    func close() async {
        // A channel that has ended already has nothing to close.
        guard task.state == .running, task.closeCode == .invalid else { return }
        task.cancel(with: .goingAway, reason: nil)
        for _ in 0..<20 where task.state != .completed {
            try? await Task.sleep(for: .milliseconds(50))
        }
        task.cancel()
    }

    func send(_ message: LiveMessage) async {
        guard let data = try? JSONEncoder().encode(message) else { return }
        try? await task.send(.string(String(decoding: data, as: UTF8.self)))
    }

    /// Runs its work the first time only.
    private final class Once: @unchecked Sendable {
        private let lock = NSLock()
        private var work: (((any Error)?) -> Void)?

        init(_ work: @escaping ((any Error)?) -> Void) {
            self.work = work
        }

        func callAsFunction(_ error: (any Error)?) {
            let work = lock.withLock {
                defer { self.work = nil }
                return self.work
            }
            work?(error)
        }
    }
}

extension HostClient {
    /// Opens the live channel at `base`. Throws `HostError.unreachable` if
    /// nothing with the pinned key answers in time.
    func openLive(at base: URL, token: String, timeout: TimeInterval) async throws -> LiveAnswer {
        let socket = HostSocket(client: self, task: webSocket("/v1/devices/self/live", to: base, token: token))
        // The first answered ping is what shows it opened.
        let error = await withTaskCancellationHandler {
            await socket.pingError(within: .seconds(timeout))
        } onCancel: {
            socket.cancel()
        }
        guard let error else {
            await socket.send(.subscribe)
            return .open(socket)
        }
        socket.cancel()
        if let response = socket.response, response.statusCode != 101 { return .refused(response) }
        throw HostError.unreachable(error as? URLError ?? URLError(.networkConnectionLost))
    }
}

extension HostSocket {
    fileprivate var response: HTTPURLResponse? { task.response as? HTTPURLResponse }
}
