import Foundation
import OSLog

/// The waits between tries to reach the host: 1 s, doubling up to 30 s.
struct Backoff: Equatable {
    static let longest = Duration.seconds(30)
    private var wait = Duration.seconds(1)

    mutating func next() -> Duration {
        defer { wait = min(wait * 2, Self.longest) }
        return wait
    }

    mutating func reset() {
        self = Backoff()
    }
}

/// Keeps the live channel to the host open while the app is in use: in the
/// foreground, or playing in the background. Closes it cleanly otherwise,
/// since iOS is about to suspend the app, and reopens it when it's lost.
@MainActor
final class LiveConnection {
    enum State: Equatable {
        /// Not wanted: the app isn't in use, or the host refused the token.
        case off
        case connecting
        case connected
        /// Between tries.
        case waiting
    }

    private(set) var state = State.off {
        didSet {
            guard state != oldValue else { return }
            Self.log.info("live: \(String(describing: self.state), privacy: .public)")
            onStateChanged?()
        }
    }
    var isForeground = false { didSet { update() } }
    var isPlaying = false { didSet { update() } }

    /// How far along a sync is, for the host to show; nil while none runs.
    var syncPercent: Int? {
        didSet { if syncPercent != oldValue { sendSync() } }
    }

    /// Called when `state` changes.
    var onStateChanged: (() -> Void)?
    /// Called when the host says something.
    var onNotice: ((HostNotice) -> Void)?
    /// Called when the host refuses the token. The connection has stopped.
    var onRefused: (() -> Void)?
    /// Given the work of closing the channel, so the app can ask iOS for the
    /// time to finish it.
    var onClosing: ((Task<Void, Never>) -> Void)?

    nonisolated static let pingInterval = Duration.seconds(10)
    nonisolated static let pongTimeout = Duration.seconds(5)

    private let open: @Sendable () async throws(TransportError) -> any LiveSocket
    private let sleep: @Sendable (Duration) async throws -> Void
    private var stopped = false
    private var runner: Task<Void, Never>?
    private var socket: (any LiveSocket)?
    private var waiting: Task<Void, Never>?
    /// The message being sent: the next one waits for it, to keep their order.
    private var sending: Task<Void, Never>?

    private static let log = Logger(subsystem: "com.spiralpowered.music", category: "live")

    init(
        open: @escaping @Sendable () async throws(TransportError) -> any LiveSocket,
        sleep: @escaping @Sendable (Duration) async throws -> Void = { try await Task.sleep(for: $0) }
    ) {
        self.open = open
        self.sleep = sleep
    }

    /// Something changed that may bring the host back, or have taken it
    /// away: tries again now rather than after the wait, and checks a
    /// channel that looks open.
    func nudge() {
        waiting?.cancel()
        guard let socket else { return }
        Task {
            if await !socket.ping(within: Self.pongTimeout) { await socket.close() }
        }
    }

    /// Stops until `resume`: the host refused the token, or the session closed.
    func stop() {
        stopped = true
        update()
    }

    /// The host has new addresses or a new token.
    func resume() {
        stopped = false
        update()
        nudge()
    }

    private func sendSync() {
        guard let socket else { return }
        let message = LiveMessage.sync(percent: syncPercent)
        let previous = sending
        sending = Task {
            await previous?.value
            await socket.send(message)
        }
    }

    private func update() {
        let wanted = !stopped && (isForeground || isPlaying)
        if wanted, runner == nil {
            runner = Task { await run() }
        } else if !wanted, let runner {
            self.runner = nil
            socket = nil
            waiting = nil
            state = .off
            runner.cancel()
            onClosing?(runner)
        }
    }

    /// Connects and reconnects until cancelled or refused. Once cancelled,
    /// another run may be under way, so it touches nothing shared.
    private func run() async {
        var backoff = Backoff()
        while !Task.isCancelled {
            state = .connecting
            var atLeast = Duration.zero
            do throws(TransportError) {
                let socket = try await open()
                if !Task.isCancelled {
                    self.socket = socket
                    state = .connected
                    if syncPercent != nil { sendSync() }
                }
                let proven = await watch(socket)
                if !Task.isCancelled { self.socket = nil }
                // One that opens and drops at once still waits longer each time.
                if proven { backoff.reset() }
            } catch {
                guard !Task.isCancelled else { return }
                switch error {
                case .unauthorized:
                    stop()
                    onRefused?()
                    return
                case .busy(let seconds):
                    atLeast = .seconds(seconds)
                default:
                    Self.log.info("live: no channel: \(String(describing: error), privacy: .public)")
                }
            }
            guard !Task.isCancelled else { return }
            state = .waiting
            if await wait(max(backoff.next(), atLeast)) { backoff.reset() }
        }
    }

    private func heard(_ notice: HostNotice) {
        Self.log.info("live: the host says \(notice.rawValue, privacy: .public)")
        onNotice?(notice)
    }

    /// Returns once the channel is over: closed, dead (the host missed a
    /// ping) or cancelled here. Whether the host answered any ping on it.
    private func watch(_ socket: any LiveSocket) async -> Bool {
        let sleep = sleep
        return await withTaskGroup(of: Bool.self) { group in
            group.addTask {
                while let notice = await socket.next() {
                    await self.heard(notice)
                }
                return false
            }
            group.addTask {
                var proven = false
                while (try? await sleep(Self.pingInterval)) != nil,
                      await socket.ping(within: Self.pongTimeout) {
                    proven = true
                }
                return proven
            }
            var proven = await group.next() ?? false
            group.cancelAll()
            // Which also ends the other task.
            await socket.close()
            for await other in group { proven = proven || other }
            return proven
        }
    }

    /// Waits, unless nudged. Returns whether it was.
    private func wait(_ duration: Duration) async -> Bool {
        let sleep = sleep
        let wait = Task { _ = try? await sleep(duration) }
        waiting = wait
        await withTaskCancellationHandler {
            await wait.value
        } onCancel: {
            wait.cancel()
        }
        if !Task.isCancelled { waiting = nil }
        return wait.isCancelled
    }
}
