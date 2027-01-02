import Foundation
import OSLog
import SpiralCore

/// Writes the plays on this phone to the replica, in order and off the main
/// actor: a catalog being applied would otherwise hold up the player.
final class ListenRecorder: Sendable {
    /// One for every session: when the phone pairs again, the last play of
    /// the old pairing is written before the new one looks for plays left open.
    private static let queue = DispatchQueue(label: "com.spiralpowered.music.listens", qos: .utility)

    private let replica: Replica
    private static let log = Logger(subsystem: "com.spiralpowered.music", category: "listens")

    /// Also keeps the play an earlier run of the app was killed during.
    init(replica: Replica) {
        self.replica = replica
        write { _ = try $0.recoverOpenListen() }
    }

    /// A play goes on, and got this far.
    func save(_ listen: LocalListen) {
        write { try $0.checkpointListen(listen: listen) }
    }

    /// A play ended.
    func record(_ listen: LocalListen, _ end: ListenEnd) {
        write { _ = try $0.recordListen(listen: listen, end: end) }
    }

    /// Returns once everything handed over before is written.
    func written() async {
        await withCheckedContinuation { continuation in
            Self.queue.async { continuation.resume() }
        }
    }

    private func write(_ body: @escaping @Sendable (Replica) throws -> Void) {
        let replica = replica
        Self.queue.async {
            do { try body(replica) } catch {
                Self.log.error("listens: not written: \(String(describing: error), privacy: .public)")
            }
        }
    }
}

/// What the listening history needs from the host.
protocol ListenTransport: Sendable {
    /// `POST /v1/listens`.
    func sendListens(_ body: Data) async throws(TransportError) -> Data
    /// `GET /v1/listens?epoch=&after=&last=`.
    func listens(from place: ListensPlace) async throws(TransportError) -> Data
}

/// Brings the listening history together with the host's: sends the plays it
/// doesn't have, then reads what's new. The replica keeps plays until the host
/// has answered for them, so a failure here only leaves them for next time, and
/// with a host too old for this they wait until it's updated. One exchange at
/// a time.
actor ListenSync {
    private let replica: Replica
    private let recorder: ListenRecorder
    private let transport: any ListenTransport
    private let worker: ReplicaWorker
    private var last: Task<Void, Never>?
    private var closed = false
    private let log = Logger(subsystem: "com.spiralpowered.music", category: "listens")

    init(
        replica: Replica, recorder: ListenRecorder, transport: any ListenTransport,
        worker: ReplicaWorker = .background
    ) {
        self.replica = replica
        self.recorder = recorder
        self.transport = transport
        self.worker = worker
    }

    /// Sends the plays the host doesn't have.
    func send() async {
        await exchange { try await self.sendPending() }
    }

    /// Sends, then reads the host's history. Sync the catalog first: its
    /// apply drops the plays of tracks that are gone.
    func sync() async {
        await exchange {
            try await self.sendPending()
            try await self.readNew()
        }
    }

    func close() {
        closed = true
        last?.cancel()
    }

    private func exchange(_ work: @escaping @Sendable () async throws -> Void) async {
        let previous = last
        let task = Task {
            await previous?.value
            do { try await work() } catch {
                log.info("listens: stopped: \(String(describing: error), privacy: .public)")
            }
        }
        last = task
        await task.value
    }

    private func sendPending() async throws {
        await recorder.written()
        let replica = replica
        var sent = 0
        while !closed, let pending = try await worker.run({ try replica.pendingListens() }) {
            let answer = try await transport.sendListens(pending.body)
            try await worker.run { try replica.listensUploadedJson(sent: pending.body, response: answer) }
            sent += 1
        }
        if sent > 0 { log.info("listens: sent \(sent) uploads") }
    }

    private func readNew() async throws {
        let replica = replica
        while !closed {
            let place = try await worker.run { try replica.listensPlace() }
            let body = try await transport.listens(from: place)
            let outcome = try await worker.run { try replica.applyListensPageJson(json: body) }
            guard case .applied(_, more: true) = outcome else { return }
        }
    }
}
