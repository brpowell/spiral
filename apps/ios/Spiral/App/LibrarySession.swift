import Foundation
import Network
import Observation
import OSLog
import SpiralCore
import UIKit

/// Where syncing stands, for the toolbar.
enum SyncStatus: Equatable {
    case idle
    case syncing
    case failed(SyncFailure)
}

/// How far the covers download after a sync has got.
struct ArtworkProgress: Equatable {
    var done: Int
    var total: Int
}

enum SyncFailure: Equatable {
    /// With why: no answer, or a different key at the saved address.
    case unreachable(String)
    case busy
    case removed
    case other(String)
}

/// A download's progress or end, as the background session tells them.
private enum DownloadUpdate: Sendable {
    case progress(DownloadProgress)
    case ended(String)
}

/// Everything that depends on one paired host: its replica, the sync engine,
/// the lists and artwork. The app makes one when a host is saved and closes it
/// when the host is forgotten.
@MainActor
@Observable
final class LibrarySession {
    private(set) var host: SavedHost
    private(set) var status = SyncStatus.idle
    private(set) var lastSynced: Date? {
        didSet { UserDefaults.standard.set(lastSynced, forKey: Self.lastSyncedKey) }
    }
    /// Set while covers are downloading after a sync.
    private(set) var artworkProgress: ArtworkProgress?
    let library: LibraryModel
    /// Download statuses, progress and the plan, for the controls.
    let downloadsModel: DownloadsModel
    let artwork: ArtworkStore
    let player: Player
    /// Shows this phone as connected on the host while the app is in use.
    let live: LiveConnection
    /// What the host shows here: its theme.
    let customization: Customization

    /// Called once the host refuses the token.
    var onRemoved: (() -> Void)?

    private let transport: HostTransport
    private let engine: SyncEngine
    private let listens: ListenSync
    let downloads: DownloadEngine
    private let replica: Replica
    private var retry: Task<Void, Never>?
    /// The sync under way: launch and becoming active both ask for one, and
    /// the second waits for the first rather than starting (and prefetching)
    /// again.
    private var running: Task<Void, Never>?
    private var prefetch: Task<Void, Never>?
    /// Every cover the replica names is on disk. Cleared when a sync brings
    /// changes; while it's unset, each sync tries again.
    private var artworkComplete = false
    private var closed = false
    private let paths = NWPathMonitor()
    @ObservationIgnored private var syncProgress = SyncProgress()
    /// Progress and ends of downloads, in the order the session told them.
    private let downloadUpdates: AsyncStream<DownloadUpdate>.Continuation

    static let lastSyncedKey = "lastSynced"

    /// `after`: the previous pairing's downloads being deleted; downloads
    /// wait for it.
    init(host: SavedHost, replica: Replica, after: Task<Void, Never>? = nil) {
        self.host = host
        self.replica = replica
        transport = HostTransport(host: host)
        engine = SyncEngine(replica: replica, transport: transport)
        let recorder = ListenRecorder(replica: replica)
        let listens = ListenSync(replica: replica, recorder: recorder, transport: transport)
        self.listens = listens
        let library = LibraryModel(replica: replica)
        self.library = library
        artwork = ArtworkStore(transport: transport)
        let session = BackgroundDownloads.shared
        let downloads = DownloadEngine(
            replica: replica, replicaId: host.replicaId, host: transport, downloader: session,
            deviceName: UIDevice.current.name, after: after)
        self.downloads = downloads
        let downloadsModel = DownloadsModel(replica: replica) { kick in
            switch kick {
            case .planEdited:
                // Start at once: PATCH the edit, then download or delete.
                await downloads.run(.full)
            case .cellularChanged:
                // Requests carry the setting from when they started.
                await session.cancelAll()
                await downloads.run(.files)
            }
        }
        self.downloadsModel = downloadsModel
        library.onTracksChanged = { Task { await downloadsModel.reload() } }
        Task {
            await downloads.observe { state in
                Task { @MainActor in await downloadsModel.engineChanged(state) }
            }
            await downloadsModel.reload()
        }
        // Progress and ends arrive in order on the session's delegate queue;
        // one stream keeps that order, so late progress can't follow an end.
        let (updates, downloadUpdates) = AsyncStream.makeStream(of: DownloadUpdate.self)
        self.downloadUpdates = downloadUpdates
        Task { @MainActor in
            for await update in updates {
                switch update {
                case .progress(let progress): downloadsModel.progressed(progress)
                case .ended(let trackId): downloadsModel.ended(trackId)
                }
            }
        }
        session.onProgress = { downloadUpdates.yield(.progress($0)) }
        player = Player(
            transport: transport, artwork: artwork, files: HeldFiles(replica: replica, folder: .standard),
            artworkHash: { library.artwork(for: $0) })
        let transport = transport
        let live = LiveConnection { () async throws(TransportError) in try await transport.openLive() }
        self.live = live
        customization = Customization(host: transport)
        lastSynced = UserDefaults.standard.object(forKey: Self.lastSyncedKey) as? Date
        library.start()
        reportSyncProgress()
        // A refused token while streaming: a sync confirms it and shows the
        // removed state, as when a sync finds it first.
        player.onUnauthorized = { [weak self] in Task { await self?.sync() } }
        player.onPlayingChanged = { live.isPlaying = $0 }
        // A refused token on the live channel: the same.
        live.onRefused = { [weak self] in Task { await self?.sync() } }
        live.onNotice = { [weak self] notice in
            switch notice {
            case .planChanged: Task { await self?.planChanged() }
            case .customizationChanged: Task { await self?.customization.refresh() }
            }
        }
        live.onStateChanged = { [weak self] in self?.keepAwake() }
        live.onClosing = { Self.finishInBackground($0, named: "Close live channel") }
        paths.pathUpdateHandler = { _ in Task { @MainActor in live.nudge() } }
        paths.start(queue: .main)
        // Syncing after playback ends is one of the times the design asks for.
        // The app may be in the background, and nothing keeps it running now.
        player.onEnded = { [weak self] in
            Self.finishInBackground(Task { await self?.sync() }, named: "Sync after playback")
        }
        player.onListenProgress = { recorder.save($0) }
        player.onListen = { listen, end in
            recorder.record(listen, end)
            Task { await listens.send() }
        }
        // A held file was missing: download it again.
        player.onMissingFile = { Task { await downloads.run(.files) } }
        session.onEvent = { event in
            switch event {
            case .finished(let download): downloadUpdates.yield(.ended(download.trackId))
            case .failed(let download?, _): downloadUpdates.yield(.ended(download.trackId))
            default: break
            }
            Task {
                switch event {
                case .finished:
                    await downloads.run(.files)
                case .failed(let download, let cancelled):
                    if let download {
                        await downloads.failed(trackId: download.trackId, cancelled: cancelled)
                    }
                    // Start the next one; no plan sync per failure.
                    await downloads.run(.files)
                case .eventsDelivered:
                    // A background launch: record what arrived and start the
                    // next downloads, but hand control back to iOS in time.
                    await downloads.run(.files, waitingAtMost: 8)
                    session.finishedHandlingEvents()
                }
            }
        }
    }

    /// Tells the host how far along the sync is, now and, at most twice a
    /// second, whenever that changes.
    private func reportSyncProgress() {
        guard !closed else { return }
        let work = withObservationTracking {
            SyncProgress.Work(
                // Fetched and applied, then the download plan.
                catalog: running == nil ? nil : status == .syncing ? 0 : 0.5,
                covers: artworkProgress,
                downloads: downloadsModel.batchProgress)
        } onChange: { [weak self] in
            Task { @MainActor in
                try? await Task.sleep(for: .milliseconds(500))
                self?.reportSyncProgress()
            }
        }
        live.syncPercent = syncProgress.update(work)
        keepAwake()
    }

    /// Keeps the phone from locking itself during a sync, which would suspend
    /// the app. Not while the host is away: a sync may wait for it for hours.
    private func keepAwake() {
        UIApplication.shared.isIdleTimerDisabled =
            !closed && live.syncPercent != nil && live.state == .connected
    }

    /// The same host with new addresses (a reconnect).
    func update(_ host: SavedHost) {
        self.host = host
        Task {
            await transport.update(host)
            if !closed { live.resume() }
        }
    }

    /// Asks iOS to hold off suspending the app until `work` is done.
    private static func finishInBackground(_ work: Task<Void, Never>, named name: String) {
        var id = UIBackgroundTaskIdentifier.invalid
        func end() {
            UIApplication.shared.endBackgroundTask(id)
            id = .invalid
        }
        id = UIApplication.shared.beginBackgroundTask(withName: name) { end() }
        Task {
            await work.value
            end()
        }
    }

    /// Syncs now, or joins the sync already running. Returns when it's done,
    /// for pull to refresh.
    func sync() async {
        guard !closed else { return }
        if let running {
            await running.value
            return
        }
        let task = Task { await runSync() }
        running = task
        await task.value
        running = nil
    }

    /// This phone's downloads were changed on the host: sync at once. A sync
    /// already running may be past fetching the plan, so then just that again.
    private func planChanged() async {
        guard !closed else { return }
        if running == nil {
            await sync()
        } else {
            await downloads.run(.full)
        }
    }

    private func runSync() async {
        retry?.cancel()
        retry = nil
        status = .syncing
        do {
            let result = try await engine.sync()
            guard !closed else { return }
            status = .idle
            lastSynced = .now
            if case .upToDate = result, artworkComplete {} else { prefetchArtwork() }
            await listens.sync()
            // After the downloads pass, whose hello carries the capabilities.
            await downloads.run(.full)
            await customization.refresh()
        } catch {
            guard !closed else { return }
            status = Self.status(after: error)
            switch error {
            case .unauthorized:
                player.shutdown()
                live.stop()
                onRemoved?()
            case .busy(let seconds): scheduleRetry(after: seconds)
            default:
                // Offline: still record files that finished meanwhile.
                await downloads.run(.record)
            }
        }
    }

    /// What a failed sync shows. Only a sync that was cancelled (the session
    /// closing) goes back to idle; anything the host or network did is shown.
    static func status(after error: SyncError) -> SyncStatus {
        switch error {
        case .unauthorized: .failed(.removed)
        case .busy: .failed(.busy)
        case .unreachable(let message): .failed(.unreachable(message))
        case .cancelled: .idle
        case .host(let code, let message): .failed(.other("\(code): \(message)"))
        case .replica(let message): .failed(.other(message))
        }
    }

    /// Downloads the offline size of every cover and artist portrait, in the
    /// background: pull to refresh doesn't wait for it. A newer sync restarts
    /// it; what's already on disk isn't fetched again.
    private func prefetchArtwork() {
        prefetch?.cancel()
        artworkProgress = nil
        artworkComplete = false
        let replica = replica
        let artwork = artwork
        prefetch = Task { [weak self] in
            let started = ContinuousClock.now
            guard let hashes = try? await ReplicaWorker.background.run({ try replica.artworkHashes() }),
                  !Task.isCancelled
            else { return }
            await artwork.prune(keeping: Set(hashes))
            let complete = await artwork.prefetch(hashes) { done, total in
                // A newer prefetch has its own progress.
                guard !Task.isCancelled else { return }
                self?.artworkProgress = ArtworkProgress(done: done, total: total)
            }
            guard let self, !Task.isCancelled else { return }
            artworkProgress = nil
            artworkComplete = complete
            Self.log.info("artwork: \(hashes.count, privacy: .public) covers, complete \(complete, privacy: .public), in \(ContinuousClock.now - started, privacy: .public)")
        }
    }

    private static let log = Logger(subsystem: "com.spiralpowered.music", category: "artwork")

    private func scheduleRetry(after seconds: TimeInterval) {
        retry?.cancel()
        retry = Task { [weak self] in
            try? await Task.sleep(for: .seconds(seconds))
            guard !Task.isCancelled else { return }
            await self?.sync()
        }
    }

    /// Stops syncing and listening. The replica closes once nothing holds it.
    /// Returns once the download engine has stopped, so the caller can
    /// delete the downloads without a pass recreating them.
    @discardableResult
    func close() -> Task<Void, Never> {
        closed = true
        retry?.cancel()
        prefetch?.cancel()
        artworkProgress = nil
        player.shutdown()
        live.stop()
        keepAwake()
        paths.cancel()
        library.stop()
        downloadUpdates.finish()
        let downloads = downloads
        return Task {
            await engine.cancel()
            await listens.close()
            await downloads.close()
        }
    }
}
