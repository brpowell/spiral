import Foundation
import OSLog
import SpiralCore

/// Why a sync failed.
enum SyncError: Error, Equatable {
    /// The host refused the token (401/403): it removed this device.
    case unauthorized
    /// The host asked to wait (`Retry-After`). Until then `sync()` fails with
    /// this at once, without asking the host.
    case busy(retryAfter: TimeInterval)
    case unreachable(String)
    case host(status: Int, message: String)
    /// The replica refused the bytes or couldn't write them.
    case replica(String)
    case cancelled

    init(_ error: TransportError) {
        switch error {
        case .unreachable(let message): self = .unreachable(message)
        case .unauthorized: self = .unauthorized
        case .busy(let seconds): self = .busy(retryAfter: seconds)
        case .status(let status, let message): self = .host(status: status, message: message)
        case .cancelled: self = .cancelled
        }
    }
}

/// What one sync did.
enum SyncResult: Equatable, Sendable {
    case upToDate
    /// Applied the changes after `since`.
    case changes(since: UInt64, cursor: SyncCursor)
    /// Replaced the replica with a snapshot.
    case snapshot(reason: SnapshotReason, cursor: SyncCursor, bytes: Int)
}

/// Brings the replica up to the host: `GET /v1/sync/state`, then whatever
/// `Replica.plan` asks for, then `PUT /v1/devices/self/sync` with the cursor it
/// reached. Swift moves the bytes; the replica (Rust) decides what to fetch and
/// applies them. One sync at a time: a call while one runs waits for that one
/// and gets its result.
actor SyncEngine {
    private let replica: Replica
    private let transport: any SyncTransport
    private let worker: ReplicaWorker
    private var running: Task<SyncResult, any Error>?
    private var notBefore: ContinuousClock.Instant?
    private let log = Logger(subsystem: "com.spiralpowered.music", category: "sync")

    init(replica: Replica, transport: any SyncTransport, worker: ReplicaWorker = .shared) {
        self.replica = replica
        self.transport = transport
        self.worker = worker
    }

    func sync() async throws(SyncError) -> SyncResult {
        if let running {
            return try await Self.result(of: running)
        }
        if let notBefore {
            let left = notBefore - .now
            if left > .zero {
                throw .busy(retryAfter: Double(left.components.seconds) + 1)
            }
            self.notBefore = nil
        }
        let task = Task { try await self.run() }
        running = task
        defer { running = nil }
        do {
            return try await Self.result(of: task)
        } catch .busy(let seconds) {
            notBefore = .now + .seconds(seconds)
            throw .busy(retryAfter: seconds)
        }
    }

    /// Stops a sync in flight. Its caller gets `.cancelled`.
    func cancel() {
        running?.cancel()
    }

    private static func result(of task: Task<SyncResult, any Error>) async throws(SyncError) -> SyncResult {
        do {
            return try await task.value
        } catch let error as SyncError {
            throw error
        } catch {
            throw .replica(String(describing: error))
        }
    }

    private func run() async throws(SyncError) -> SyncResult {
        let started = ContinuousClock.now
        let state: HostState
        do { state = try await transport.syncState() } catch { throw SyncError(error) }
        let replica = self.replica
        let action = try await worker.run { try replica.plan(host: state) }
        switch action {
        case .upToDate:
            log.info("sync: up to date at rev \(state.rev)")
            await acknowledge(SyncCursor(libraryId: state.libraryId, rev: state.rev))
            return .upToDate
        case .fetchChanges(let since):
            let body: Data
            do { body = try await transport.changes(libraryId: state.libraryId, since: since) } catch {
                throw SyncError(error)
            }
            try Task.checkCancellation(or: SyncError.cancelled)
            let outcome = try await worker.run { try replica.applyChangesJson(json: body) }
            switch outcome {
            case .applied(let update):
                log.info("sync: applied \(body.count) bytes of changes since rev \(since) to rev \(update.cursor.rev) in \(ContinuousClock.now - started, privacy: .public)")
                await acknowledge(update.cursor)
                return .changes(since: since, cursor: update.cursor)
            case .needsSnapshot(let reason):
                log.info("sync: changes since rev \(since) need a snapshot (\(String(describing: reason), privacy: .public))")
                return try await snapshot(reason: reason, started: started)
            }
        case .snapshot(let reason):
            return try await snapshot(reason: reason, started: started)
        }
    }

    private func snapshot(reason: SnapshotReason, started: ContinuousClock.Instant) async throws(SyncError) -> SyncResult {
        let body: Data
        do { body = try await transport.snapshot() } catch { throw SyncError(error) }
        try Task.checkCancellation(or: SyncError.cancelled)
        let fetched = ContinuousClock.now
        let replica = self.replica
        let update = try await worker.run { try replica.applySnapshotJson(json: body) }
        log.info("sync: snapshot (\(String(describing: reason), privacy: .public)) of \(body.count) bytes fetched in \(fetched - started, privacy: .public), applied in \(ContinuousClock.now - fetched, privacy: .public)")
        await acknowledge(update.cursor)
        return .snapshot(reason: reason, cursor: update.cursor, bytes: body.count)
    }

    /// Tells the host this device now holds `cursor`, so it can show when it
    /// last synced. The sync stands whether or not the host hears it: an
    /// older host without the route, or a dropped connection, only leaves its
    /// "last synced" behind until the next sync.
    private func acknowledge(_ cursor: SyncCursor) async {
        if Task.isCancelled { return }
        do {
            try await transport.synced(cursor)
        } catch {
            log.info("sync: the host didn't take the sync at rev \(cursor.rev): \(String(describing: error), privacy: .public)")
        }
    }
}

extension Task where Success == Never, Failure == Never {
    static func checkCancellation<E: Error>(or error: E) throws(E) {
        if isCancelled { throw error }
    }
}

/// Runs blocking replica calls (applies and reads, which can take seconds on
/// a big library) on a queue of their own, so they hold neither the main
/// actor nor a thread of Swift's cooperative pool.
final class ReplicaWorker: Sendable {
    static let shared = ReplicaWorker(label: "com.spiralpowered.music.replica")
    /// For reads nobody is waiting on, such as the covers to prefetch.
    static let background = ReplicaWorker(label: "com.spiralpowered.music.replica.background", qos: .utility)

    private let queue: DispatchQueue

    init(label: String, qos: DispatchQoS = .userInitiated) {
        queue = DispatchQueue(label: label, qos: qos, attributes: .concurrent)
    }

    func run<T: Sendable>(_ body: @escaping @Sendable () throws -> T) async throws(SyncError) -> T {
        let result: Result<T, SyncError> = await withCheckedContinuation { continuation in
            queue.async {
                continuation.resume(returning: Result { () throws(SyncError) -> T in
                    do { return try body() } catch { throw SyncError.replica(String(describing: error)) }
                })
            }
        }
        return try result.get()
    }
}
