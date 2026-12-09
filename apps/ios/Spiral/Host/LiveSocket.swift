import Foundation

/// The live channel to the host (`GET /v1/devices/self/live`): a WebSocket
/// that shows this phone as connected there while it's open.
protocol LiveSocket: AnyObject, Sendable {
    /// Returns once the channel has closed or broken, whoever did it.
    func ended() async
    /// Whether the host answers a ping in time.
    func ping(within timeout: Duration) async -> Bool
    /// Says goodbye, so the host knows at once, and returns when the channel
    /// has closed.
    func close() async
}

/// Messages to the host on the live channel: `DeviceMessage` in
/// `libs/sync/src/live.rs`. Anything the host sends is ignored for now.
struct LiveMessage: Encodable {
    let v = 1
    let type: String
    let types: [String]

    /// Which of the host's messages this app wants. It sends none yet.
    static let subscribe = LiveMessage(type: "subscribe", types: [])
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

    func ended() async {
        while (try? await task.receive()) != nil {}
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

    fileprivate func subscribe() async {
        guard let data = try? JSONEncoder().encode(LiveMessage.subscribe) else { return }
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
            await socket.subscribe()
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
