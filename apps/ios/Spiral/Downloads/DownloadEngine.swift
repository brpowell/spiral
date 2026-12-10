import Foundation
import OSLog
import SpiralCore

/// A download plan from the host, with its `ETag`.
struct PlanAnswer: Equatable, Sendable {
    let body: Data
    let etag: String?
}

/// What the download engine needs from the host, so tests can stand one in.
protocol DownloadHost: Sendable {
    /// `PUT /v1/devices/self` with `supports_downloads` and `free_bytes`.
    func hello(deviceName: String, freeBytes: UInt64?) async throws(TransportError)
    /// `GET /v1/devices/self/downloads/plan`; nil for 304 Not Modified.
    func downloadPlan(ifNoneMatch etag: String?) async throws(TransportError) -> PlanAnswer?
    /// `PATCH /v1/devices/self/downloads/plan`: the answer is the whole plan.
    func patchDownloadPlan(_ body: Data) async throws(TransportError) -> PlanAnswer
    /// `PUT /v1/devices/self/downloads`: the answer's JSON body.
    func reportHeld(_ body: Data) async throws(TransportError) -> Data
    /// Where to download audio from, and the token to send.
    func downloadEndpoint() async throws(TransportError) -> (base: URL, token: String)
}

/// Keeps the files on this phone in step with the download plan. The replica
/// (Rust) decides what to download, delete and report; this does the
/// networking and the file work and records each step there:
///
/// 1. Files the background session finished are moved into place, recorded
///    with `recordDownload`, and the file each replaced is deleted.
/// 2. Once per launch, files the replica doesn't hold are deleted (a crash
///    between recording and deleting leaves them behind).
/// 3. Pending removals are recorded, then their files deleted.
/// 4. With the host: hello (free space), the held set (a delta, or an
///    inventory when the host asks), the plan edits not yet sent, then the
///    plan itself, revalidated with its `ETag`. The held set goes first so
///    a switch-off with Keep pins what the phone holds now.
/// 5. Downloads start in queue order, at most `maxHandedOver` in iOS's hands
///    at once, and never into the last `reserveBytes` of free space. With
///    no room for any, the engine is `pausedForSpace` until a later pass
///    finds some.
///
/// A download event runs a lighter `.files` pass (steps 1–3, a report if
/// anything changed, and 5), never the plan sync, and a background launch
/// starts with a `.record` pass (1–3 only, no network).
///
/// One pass at a time: a call while one runs waits for it, and the pass runs
/// once more (the largest kind asked for) when it's done, so nothing that
/// happened meanwhile is missed.
actor DownloadEngine {
    /// How much a pass does.
    enum Pass: Int, Comparable, Sendable {
        /// Record finished files, delete strays and removals. No network.
        case record
        /// `record`, report the held set if it changed, start downloads.
        case files
        /// Everything: hello, held set, plan edits, plan, then `files`.
        case full

        static func < (a: Pass, b: Pass) -> Bool { a.rawValue < b.rawValue }
    }

    /// Downloads iOS has at once, downloading or waiting their turn. Many,
    /// since it works through them while the app is suspended, and wakes it
    /// for more only once all are done. How many download at a time is the
    /// host's to limit (`http2_max_concurrent_streams`).
    static let maxHandedOver = 200
    /// Free space left alone for the rest of the phone.
    static let reserveBytes: UInt64 = 1 << 30
    /// Failed downloads in a row after which no new download starts for a
    /// while: the host can't send audio at all (its music drive is gone).
    static let hostFailureLimit = 3

    private let replica: Replica
    private let replicaId: String
    private let host: any DownloadHost
    private let downloader: any FileDownloading
    private let folder: DownloadFolder
    private let deviceName: String
    private let worker: ReplicaWorker
    private let etags: ETagStore
    private let freeBytes: @Sendable () -> UInt64?
    private let now: @Sendable () -> ContinuousClock.Instant

    private var running: Task<Void, Never>?
    /// The pass to run once the current one is done.
    private var pending: Pass?
    private var cleaned = false
    private var closed = false
    /// A pass waits for this first: the previous pairing's files being deleted.
    private var after: Task<Void, Never>?
    /// Tracks whose last download failed, and when to try again.
    private var backoff: [String: (failures: Int, until: ContinuousClock.Instant)] = [:]
    /// Downloads that failed in a row, of any track; reset by any success.
    private var failuresInARow = 0
    /// No download starts before this, after `hostFailureLimit` failures in a row.
    private var hostBackoff: (count: Int, until: ContinuousClock.Instant)?
    /// Nothing downloads, since the next in the queue doesn't fit in the free
    /// space above `reserveBytes`. Worked out again by every pass, network or not.
    private(set) var pausedForSpace = false
    /// Files are downloading. Worked out again by every pass.
    private var downloading = false
    /// Told after a pass that may have changed what's held or wanted, or
    /// changed `State`, on the engine's actor.
    private var onPass: (@Sendable (State) -> Void)?
    /// The pass under way recorded, removed or took a plan.
    private var touched = false
    /// The state last told.
    private var told: State?
    /// Passes started, by kind, for tests.
    private(set) var passes: [Pass] = []
    private let log = Logger(subsystem: "com.spiralpowered.music", category: "downloads")

    init(
        replica: Replica,
        replicaId: String,
        host: any DownloadHost,
        downloader: any FileDownloading,
        folder: DownloadFolder = .standard,
        deviceName: String,
        worker: ReplicaWorker = .background,
        etags: ETagStore = ETagStore(),
        freeBytes: (@Sendable () -> UInt64?)? = nil,
        now: @escaping @Sendable () -> ContinuousClock.Instant = { .now },
        after: Task<Void, Never>? = nil
    ) {
        self.after = after
        self.replica = replica
        self.replicaId = replicaId
        self.host = host
        self.downloader = downloader
        self.folder = folder
        self.deviceName = deviceName
        self.worker = worker
        self.etags = etags
        self.freeBytes = freeBytes ?? { folder.freeBytes() }
        self.now = now
    }

    /// What the UI shows of the engine, after a pass.
    struct State: Equatable, Sendable {
        var pausedForSpace: Bool
        var downloading = false
    }

    /// Sets what to tell after each pass.
    func observe(_ onPass: (@Sendable (State) -> Void)?) {
        self.onPass = onPass
    }

    /// Runs a pass, or joins the one running and has it go again. Returns
    /// once a pass of at least `kind` has started after this call and ended:
    /// true then, false if the engine is closed.
    @discardableResult
    func run(_ kind: Pass = .full) async -> Bool {
        guard !closed else { return false }
        let mark = passes.count
        pending = max(pending ?? kind, kind)
        if let running {
            await running.value
            // The loop below never ends with a pass pending, and it clears
            // `running` itself before ending, so by now this call's pass ran.
            return passes.count > mark
        }
        let task = Task {
            while let next = pending, !closed {
                pending = nil
                touched = false
                await pass(next)
                let state = State(pausedForSpace: pausedForSpace, downloading: downloading)
                if !closed, touched || state != told {
                    told = state
                    onPass?(state)
                }
            }
            // In the same actor turn as the loop's last check: a call after
            // this starts a new task instead of joining a finished one.
            running = nil
        }
        running = task
        await task.value
        return passes.count > mark
    }

    /// Runs a `.files` pass, but waits at most `seconds` for it: a
    /// background launch must hand control back to iOS in time. The pass
    /// carries on while the app stays awake.
    nonisolated func run(_ kind: Pass, waitingAtMost seconds: Double) async {
        let pass = Task { _ = await self.run(kind) }
        let timer = Task { try? await Task.sleep(for: .seconds(seconds)) }
        // Not a task group: it would wait for the pass anyway.
        await withCheckedContinuation { (continuation: CheckedContinuation<Void, Never>) in
            let once = ResumeOnce(continuation)
            Task { await pass.value; once.resume() }
            Task { await timer.value; once.resume() }
        }
        timer.cancel()
    }

    /// A download ended without a file: wait before trying that track again
    /// (1 min, doubling to 1 h), so a track the host can't send doesn't loop.
    /// After `hostFailureLimit` failures in a row of any tracks, no download
    /// starts for a while (1 min, doubling to 1 h), so a host that can't
    /// send any audio isn't asked for the whole queue.
    func failed(trackId: String, cancelled: Bool) {
        guard !cancelled else { return }
        let failures = (backoff[trackId]?.failures ?? 0) + 1
        backoff[trackId] = (failures, now() + .seconds(Self.backoffSeconds(failures)))
        failuresInARow += 1
        if failuresInARow >= Self.hostFailureLimit {
            let count = (hostBackoff?.count ?? 0) + 1
            hostBackoff = (count, now() + .seconds(Self.backoffSeconds(count)))
            failuresInARow = 0
            log.info("downloads: \(Self.hostFailureLimit) failures in a row, waiting \(Self.backoffSeconds(count)) s")
        }
    }

    /// 1 min, doubling with each failure, at most 1 h.
    static func backoffSeconds(_ failures: Int) -> Int {
        min(60 * (1 << min(max(failures, 1) - 1, 6)), 3600)
    }

    private func succeeded(_ trackId: String) {
        backoff[trackId] = nil
        failuresInARow = 0
        hostBackoff = nil
    }

    /// Stops for good: the host was forgotten or the session closed. Cancels
    /// the pass under way and returns once it has stopped, so nothing it does
    /// can land after the caller deletes the files.
    func close() async {
        closed = true
        pending = nil
        guard let running else { return }
        running.cancel()
        await running.value
    }

    // MARK: A pass

    private func pass(_ kind: Pass) async {
        // A pass that doesn't get to starting downloads (offline, a record
        // pass) still works out the pause, so a stale one doesn't show.
        if await !passReachingSchedule(kind), !closed {
            if let found = await nextDownloads() {
                downloading = !found.inFlight.isEmpty
                pausedForSpace = !downloading && Self.blocked(found.next.first, free: freeBytes())
            }
        }
    }

    /// The pass itself. True if it got to `schedule()`.
    private func passReachingSchedule(_ kind: Pass) async -> Bool {
        if let after {
            await after.value
            self.after = nil
        }
        passes.append(kind)
        do {
            try folder.prepare()
        } catch {
            log.error("downloads: can't prepare the folder: \(String(describing: error), privacy: .public)")
            return false
        }
        var changed = await receiveArrivals()
        if changed { touched = true }
        guard !closed else { return false }
        if !cleaned {
            await removeStrays()
            cleaned = true
        }
        guard !closed else { return false }
        if await applyRemovals() {
            changed = true
            touched = true
        }
        guard kind > .record, !closed else { return false }
        do throws(TransportError) {
            if kind == .full {
                do {
                    try await host.hello(deviceName: deviceName, freeBytes: freeBytes())
                } catch .busy {
                    // A rename held back: the host stores the download fields anyway.
                }
                guard !closed else { return false }
                try await report()
                guard !closed else { return false }
                try await sendPlanEdits()
                guard !closed else { return false }
                try await fetchPlan()
                guard !closed else { return false }
                // A new plan may have unwanted something.
                if await applyRemovals() {
                    touched = true
                    try await report()
                }
            } else if changed {
                try await report()
            }
        } catch {
            log.info("downloads: \(String(describing: kind), privacy: .public) pass stopped: \(String(describing: error), privacy: .public)")
            return false
        }
        guard !closed else { return false }
        await schedule(kind)
        return true
    }

    /// Records each finished file. Another pairing's files are deleted.
    /// True if any was recorded.
    private func receiveArrivals() async -> Bool {
        var recorded = false
        for arrival in folder.arrivals() {
            guard !closed else { break }
            guard arrival.replicaId == replicaId else {
                folder.discard(arrival.fileName)
                continue
            }
            let size: UInt64
            do {
                size = try folder.accept(arrival)
            } catch {
                log.error("downloads: can't move \(arrival.fileName, privacy: .public): \(String(describing: error), privacy: .public)")
                folder.discard(arrival.fileName)
                continue
            }
            let file = HeldFile(
                trackId: arrival.trackId, audioVersion: arrival.audioVersion,
                byteSize: size, fileName: arrival.fileName)
            let replica = replica
            do {
                let old = try await worker.run { try replica.recordDownload(file: file) }
                succeeded(arrival.trackId)
                recorded = true
                if let old, old != arrival.fileName { folder.remove(old) }
                log.info("downloads: holding \(arrival.trackId, privacy: .public) (\(size) bytes)")
            } catch {
                // SizeMismatch or NotInCatalog: nothing was recorded.
                log.error("downloads: \(arrival.trackId, privacy: .public) not kept: \(String(describing: error), privacy: .public)")
                folder.remove(arrival.fileName)
                failed(trackId: arrival.trackId, cancelled: false)
            }
        }
        return recorded
    }

    /// Deletes files the replica doesn't hold.
    private func removeStrays() async {
        let replica = replica
        guard let held = try? await worker.run({ try replica.heldFiles() }) else { return }
        let keep = Set(held.map(\.fileName))
        for name in folder.fileNames() where !keep.contains(name) {
            log.info("downloads: removing stray file \(name, privacy: .public)")
            folder.remove(name)
        }
    }

    /// Records each pending removal, then deletes its file. True if any.
    @discardableResult
    private func applyRemovals() async -> Bool {
        let replica = replica
        guard let removals = try? await worker.run({ try replica.pendingRemovals() }), !removals.isEmpty else {
            return false
        }
        for removal in removals {
            let trackId = removal.file.trackId
            if let name = try? await worker.run({ try replica.recordRemoval(trackId: trackId) }) {
                folder.remove(name)
            }
        }
        log.info("downloads: removed \(removals.count) files")
        return true
    }

    /// Sends the held set: a delta, or the whole set when the host asks.
    private func report() async throws(TransportError) {
        let replica = replica
        for _ in 0..<2 {
            guard let request = try? await worker.run({ try replica.nextHeldReport() }) else { return }
            let answer = try await host.reportHeld(request.body)
            let sent = request.body
            guard let outcome = try? await worker.run({
                try replica.heldReportAnsweredJson(sent: sent, response: answer)
            }) else {
                log.error("downloads: the host refused the held inventory")
                return
            }
            if outcome == .acknowledged { return }
            log.info("downloads: the host asked for the whole held set")
        }
    }

    /// PATCHes the plan edits made here. The answer is the whole plan.
    private func sendPlanEdits() async throws(TransportError) {
        let replica = replica
        guard let patch = try? await worker.run({ try replica.pendingPlanPatch() }) else { return }
        let answer = try await host.patchDownloadPlan(patch.body)
        let through = patch.throughSeq
        do {
            try await worker.run { try replica.planPatchAnsweredJson(throughSeq: through, json: answer.body) }
            etags.save(answer.etag, for: replicaId)
            touched = true
        } catch {
            log.error("downloads: can't take the plan: \(String(describing: error), privacy: .public)")
        }
    }

    /// GETs the plan, revalidating the one the replica has.
    private func fetchPlan() async throws(TransportError) {
        let replica = replica
        let fromHost = (try? await worker.run { try replica.downloadPlan().fromHost }) ?? false
        let etag = fromHost ? etags.load(for: replicaId) : nil
        guard let answer = try await host.downloadPlan(ifNoneMatch: etag) else {
            log.info("downloads: plan unchanged")
            return
        }
        do {
            try await worker.run { try replica.storeDownloadPlanJson(json: answer.body) }
            etags.save(answer.etag, for: replicaId)
            touched = true
            log.info("downloads: plan updated")
        } catch {
            log.error("downloads: can't take the plan: \(String(describing: error), privacy: .public)")
        }
    }

    /// The downloads in flight that are still wanted, those no longer wanted
    /// (stale), and the queued tracks that could start now: not in flight,
    /// not finished and waiting to be recorded, not waiting after a failure.
    private func nextDownloads() async -> (
        inFlight: [FileDownload], stale: [FileDownload], next: [QueuedDownload], inFlightBytes: UInt64
    )? {
        let replica = replica
        guard let queue = try? await worker.run({ try replica.downloadQueue() }) else { return nil }
        let wanted = Dictionary(queue.map { ($0.trackId, $0.audioVersion) }, uniquingKeysWith: { a, _ in a })
        var inFlight = await downloader.inFlight()
        let stale = inFlight.filter { $0.replicaId != replicaId || wanted[$0.trackId] != $0.audioVersion }
        inFlight.removeAll { stale.contains($0) }
        // Finished but not yet recorded: don't download them again.
        let busy = Set(inFlight.map(\.trackId)).union(folder.arrivals().map(\.trackId))
        let at = now()
        let next = queue.filter { item in
            !busy.contains(item.trackId) && (backoff[item.trackId].map { $0.until <= at } ?? true)
        }
        let downloading = Set(inFlight.map(\.trackId))
        let inFlightBytes = queue.reduce(0) { $0 + (downloading.contains($1.trackId) ? $1.fileSize ?? 0 : 0) }
        return (inFlight, stale, next, inFlightBytes)
    }

    /// Whether `item` would eat into the reserve. Unknown sizes never do.
    static func blocked(_ item: QueuedDownload?, free: UInt64?) -> Bool {
        guard let size = item?.fileSize, let free else { return false }
        return free <= size + reserveBytes
    }

    /// Cancels downloads no longer wanted and starts the next ones.
    private func schedule(_ kind: Pass) async {
        guard let found = await nextDownloads() else { return }
        if !found.stale.isEmpty {
            await downloader.cancel(trackIds: Set(found.stale.map(\.trackId)))
        }
        let inFlight = found.inFlight
        let next = found.next
        // What those in flight will take is spoken for.
        var free = freeBytes().map { $0 - min($0, found.inFlightBytes) }
        // Before any early return, so the pause is never stale.
        downloading = !inFlight.isEmpty
        pausedForSpace = !downloading && Self.blocked(next.first, free: free)
        if kind == .full, downloading, let endpoint = try? await host.downloadEndpoint() {
            // The host moved: these would wait for it at its old address.
            // Each one's end starts it again.
            await downloader.cancel(notAt: endpoint.base)
        }
        let slots = Self.maxHandedOver - inFlight.count
        guard slots > 0, !next.isEmpty, !pausedForSpace else { return }
        if let hostBackoff, hostBackoff.until > now() { return }
        let endpoint: (base: URL, token: String)
        do throws(TransportError) { endpoint = try await host.downloadEndpoint() } catch { return }
        for item in next.prefix(slots) {
            guard !closed else { return }
            if let size = item.fileSize, let room = free {
                guard room > size + Self.reserveBytes else {
                    log.info("downloads: no room for more, \(room) bytes free")
                    return
                }
                free = room - size
            }
            await downloader.start(
                FileDownload(trackId: item.trackId, audioVersion: item.audioVersion, replicaId: replicaId),
                base: endpoint.base, token: endpoint.token)
            downloading = true
        }
    }
}

/// The `ETag` of the plan each pairing's replica holds, in user defaults.
struct ETagStore: @unchecked Sendable {
    var defaults: UserDefaults = .standard

    private static func key(_ replicaId: String) -> String { "downloadPlanETag-\(replicaId)" }

    func load(for replicaId: String) -> String? {
        defaults.string(forKey: Self.key(replicaId))
    }

    func save(_ etag: String?, for replicaId: String) {
        defaults.set(etag, forKey: Self.key(replicaId))
    }

    /// Forgets every pairing's: the host was forgotten.
    func removeAll() {
        for key in defaults.dictionaryRepresentation().keys where key.hasPrefix("downloadPlanETag-") {
            defaults.removeObject(forKey: key)
        }
    }
}

/// Resumes a continuation from whichever caller comes first.
private final class ResumeOnce: @unchecked Sendable {
    private let lock = NSLock()
    private var continuation: CheckedContinuation<Void, Never>?

    init(_ continuation: CheckedContinuation<Void, Never>) { self.continuation = continuation }

    func resume() {
        let continuation = lock.withLock {
            defer { self.continuation = nil }
            return self.continuation
        }
        continuation?.resume()
    }
}
