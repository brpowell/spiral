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
    /// Bytes the held files take.
    private(set) var usedBytes: UInt64 = 0
    /// Files held.
    private(set) var heldCount = 0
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
    private var generation = 0
    private static let log = Logger(subsystem: "com.spiralpowered.music", category: "downloads")

    init(
        replica: Replica,
        worker: ReplicaWorker = .shared,
        settings: DownloadSettings = DownloadSettings(),
        freeSpace: @escaping @Sendable () -> UInt64? = { DownloadFolder.standard.freeBytes() },
        kick: @escaping @Sendable (Kick) async -> Void
    ) {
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

    /// Auto-download on. `includeExcluded` is "Include them too".
    func switchOn(includeExcluded: Bool) async {
        await edit(.switchOn(clearExclusions: includeExcluded))
    }

    /// Auto-download off, keeping what's downloaded (pins it) or removing it.
    func switchOff(keepDownloaded: Bool) async {
        await edit(.switchOff(keepDownloaded: keepDownloaded))
    }

    /// What switching on would download, for its confirmation.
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

    /// Reads the statuses, the switch and the space used again.
    func reload() async {
        generation += 1
        let mine = generation
        let replica = replica
        guard let read = try? await worker.run({
            (try replica.downloadStatuses(), try replica.downloadPlan().auto, try replica.heldFiles())
        }), generation == mine else { return }
        statuses = read.0
        auto = read.1
        usedBytes = read.2.reduce(0) { $0 + $1.byteSize }
        heldCount = read.2.count
        // A download that's no longer queued is done or cancelled.
        progress = progress.filter { id, _ in
            let status = statuses[id]
            return status == .queued || status == .outOfDate
        }
    }

    /// A download wrote more.
    func progressed(_ update: DownloadProgress) {
        progress[update.trackId] = update
    }

    /// A download finished or failed: it's no longer in progress.
    func ended(_ trackId: String) {
        progress[trackId] = nil
    }

    /// The engine ended a pass.
    func engineChanged(_ state: DownloadEngine.State) async {
        pausedForSpace = state.pausedForSpace
        await reload()
    }
}
