import Foundation
import Observation
import OSLog
import SpiralCore

/// What the download controls show and do: each track's status, the
/// downloads in progress, the auto-download switch, space used, and whether
/// the engine is paused for space. Edits go through the replica, as a tap on
/// the host's device page would, and then start a pass so they take effect
/// at once.
@MainActor
@Observable
final class DownloadsModel {
    /// What to do after the model changed something.
    enum Kick: Equatable, Sendable {
        /// The plan was edited: run a full pass (it PATCHes the edit).
        case planEdited
        /// "Download over Cellular" changed: restart the downloads in
        /// flight under the new setting.
        case cellularChanged
    }

    /// Tracks that are downloaded, queued, removing or out of date, by id.
    /// A track not here is not downloaded.
    private(set) var statuses: [String: DownloadStatus] = [:]
    /// Downloads writing now, by track id.
    private(set) var progress: [String: DownloadProgress] = [:]
    /// The auto-download switch, edits not yet sent included.
    private(set) var auto = false
    /// The next download doesn't fit in the free space above the reserve.
    private(set) var pausedForSpace = false
    /// Files are downloading, as the engine says.
    private(set) var downloading = false
    /// The downloads since they last started.
    private var batch = DownloadBatch()
    /// Bytes the held files take.
    private(set) var usedBytes: UInt64 = 0
    /// Files held.
    private(set) var heldCount = 0
    /// Tracks queued or out of date: waiting to download.
    private(set) var waitingCount = 0
    /// The last edit that couldn't be recorded.
    private(set) var editError: String?
    /// "Download over Cellular", saved in user defaults.
    var overCellular: Bool {
        didSet {
            guard overCellular != oldValue else { return }
            settings.overCellular = overCellular
            let kick = kick
            Task { await kick(.cellularChanged) }
        }
    }

    private let replica: Replica
    private let worker: ReplicaWorker
    private let settings: DownloadSettings
    private let kick: @Sendable (Kick) async -> Void
    private let freeSpace: @Sendable () -> UInt64?
    /// The reload under way; a reload asked for meanwhile runs once after it.
    private var reloading: Task<Void, Never>?
    private var reloadAgain = false
    /// Engine passes reload at most once per this interval.
    private let engineReloadInterval: Duration
    private var engineReloadWaiting = false
    private var lastEngineReload: ContinuousClock.Instant?
    private static let log = Logger(subsystem: "com.spiralpowered.music", category: "downloads")

    init(
        replica: Replica,
        worker: ReplicaWorker = .shared,
        settings: DownloadSettings = DownloadSettings(),
        freeSpace: @escaping @Sendable () -> UInt64? = { DownloadFolder.standard.freeBytes() },
        engineReloadInterval: Duration = .seconds(1),
        kick: @escaping @Sendable (Kick) async -> Void
    ) {
        self.engineReloadInterval = engineReloadInterval
        self.replica = replica
        self.worker = worker
        self.settings = settings
        self.freeSpace = freeSpace
        self.kick = kick
        overCellular = settings.overCellular
    }

    func status(_ trackId: String) -> DownloadStatus {
        statuses[trackId] ?? .notDownloaded
    }

    /// An album's or playlist's tracks counted by status.
    func group(_ trackIds: [String]) -> GroupDownload {
        groupDownloadStatus(statuses: trackIds.map(status))
    }

    /// Bytes free on the phone, as iOS counts them for files the user asked for.
    func freeBytes() -> UInt64? {
        freeSpace()
    }

    // MARK: Edits

    /// Download: pins each track, replacing any exclusion.
    func download(_ trackIds: [String]) async {
        guard !trackIds.isEmpty else { return }
        await edit(.pin(trackIds: trackIds))
    }

    /// Remove download: excludes each track, replacing any pin, whether
    /// auto-download is on or off. Never a library delete.
    func removeDownload(_ trackIds: [String]) async {
        guard !trackIds.isEmpty else { return }
        await edit(.exclude(trackIds: trackIds))
    }

    /// Auto-download on, with the whole library now (songs removed earlier
    /// too), or only with songs added from now on.
    func switchOn(everything: Bool) async {
        await edit(.switchOn(everything: everything))
    }

    /// Auto-download off, keeping what's downloaded (pins it).
    func switchOff() async {
        await edit(.switchOff(keepDownloaded: true))
    }

    /// What downloading everything would still download, for its confirmation.
    func switchOnPreview() async -> SwitchOnPreview? {
        let replica = replica
        return try? await worker.run { try replica.switchOnPreview() }
    }

    private func edit(_ edit: DownloadPlanEdit) async {
        let replica = replica
        do {
            try await worker.run { try replica.editDownloadPlan(edit: edit) }
            editError = nil
        } catch {
            Self.log.error("downloads: plan edit failed: \(String(describing: error), privacy: .public)")
            editError = String(localized: "The change couldn't be saved on this phone.")
            return
        }
        await reload()
        await kick(.planEdited)
    }

    // MARK: Reads and events

    /// Reads the statuses, the switch and the space used again. Reloads
    /// don't overlap: one asked for while another runs makes that one go
    /// once more, and this returns after a read that started after the call.
    func reload() async {
        if let reloading {
            reloadAgain = true
            await reloading.value
            return
        }
        let task = Task {
            repeat {
                reloadAgain = false
                await read()
            } while reloadAgain
            reloading = nil
        }
        reloading = task
        await task.value
    }

    private struct Read: Sendable {
        var statuses: [String: DownloadStatus]
        var waiting: Int
        var queue: [(id: String, bytes: UInt64?)]
        var auto: Bool
        var held: HeldSummary
    }

    private func read() async {
        let replica = replica
        guard let read = try? await worker.run({ () throws -> Read in
            let statuses = try replica.downloadStatuses()
            let waiting = statuses.values.reduce(0) { $0 + ($1 == .queued || $1 == .outOfDate ? 1 : 0) }
            return Read(
                statuses: statuses, waiting: waiting,
                queue: try replica.downloadQueue().map { ($0.trackId, $0.fileSize) },
                auto: try replica.downloadPlan().auto,
                held: try replica.heldSummary())
        }) else { return }
        // Set only what changed: each set re-renders the rows that read it.
        if statuses != read.statuses { statuses = read.statuses }
        if waitingCount != read.waiting { waitingCount = read.waiting }
        if auto != read.auto { auto = read.auto }
        if usedBytes != read.held.bytes { usedBytes = read.held.bytes }
        if heldCount != Int(read.held.files) { heldCount = Int(read.held.files) }
        var batch = downloading ? batch : DownloadBatch()
        batch.update(queue: read.queue) { read.statuses[$0] == .downloaded }
        if self.batch != batch { self.batch = batch }
        // A download that's no longer queued is done or cancelled.
        let stillDownloading = progress.filter { id, _ in
            let status = statuses[id]
            return status == .queued || status == .outOfDate
        }
        if stillDownloading.count != progress.count { progress = stillDownloading }
    }

    /// How far along the downloads are; nil while none run.
    var batchProgress: DownloadBatch.Progress? {
        guard downloading else { return nil }
        let progress = progress
        return batch.progress { UInt64(max(progress[$0]?.written ?? 0, 0)) }
    }

    /// A download wrote more.
    func progressed(_ update: DownloadProgress) {
        progress[update.trackId] = update
    }

    /// A download finished or failed: it's no longer in progress.
    func ended(_ trackId: String) {
        progress[trackId] = nil
    }

    /// The engine ended a pass that changed something. Reloads at most once
    /// per `engineReloadInterval`: with auto-download on, every finished file
    /// ends a pass.
    func engineChanged(_ state: DownloadEngine.State) async {
        if pausedForSpace != state.pausedForSpace { pausedForSpace = state.pausedForSpace }
        if downloading != state.downloading { downloading = state.downloading }
        guard !engineReloadWaiting else { return }
        engineReloadWaiting = true
        if let lastEngineReload {
            let wait = engineReloadInterval - (ContinuousClock.now - lastEngineReload)
            if wait > .zero { try? await Task.sleep(for: wait) }
        }
        engineReloadWaiting = false
        lastEngineReload = .now
        await reload()
    }
}
