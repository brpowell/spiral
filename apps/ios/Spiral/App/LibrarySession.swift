import Foundation
import Observation
import OSLog
import SpiralCore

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
    case unreachable
    case busy
    case removed
    case other(String)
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
    let artwork: ArtworkStore

    /// Called once the host refuses the token.
    var onRemoved: (() -> Void)?

    private let transport: HostTransport
    private let engine: SyncEngine
    private let replica: Replica
    private var retry: Task<Void, Never>?
    private var prefetch: Task<Void, Never>?
    /// Every cover the replica names is on disk. Cleared when a sync brings
    /// changes; while it's unset, each sync tries again.
    private var artworkComplete = false
    private var closed = false

    static let lastSyncedKey = "lastSynced"

    init(host: SavedHost, replica: Replica) {
        self.host = host
        self.replica = replica
        transport = HostTransport(host: host)
        engine = SyncEngine(replica: replica, transport: transport)
        library = LibraryModel(replica: replica)
        artwork = ArtworkStore(transport: transport)
        lastSynced = UserDefaults.standard.object(forKey: Self.lastSyncedKey) as? Date
        library.start()
    }

    /// The same host with new addresses (a reconnect).
    func update(_ host: SavedHost) {
        self.host = host
        Task { await transport.update(host) }
    }

    /// Syncs now, or joins the sync already running. Returns when it's done,
    /// for pull to refresh.
    func sync() async {
        guard !closed else { return }
        retry?.cancel()
        retry = nil
        status = .syncing
        do {
            let result = try await engine.sync()
            guard !closed else { return }
            status = .idle
            lastSynced = .now
            if case .upToDate = result, artworkComplete {} else { prefetchArtwork() }
        } catch {
            guard !closed else { return }
            switch error {
            case .unauthorized:
                status = .failed(.removed)
                onRemoved?()
            case .busy(let seconds):
                status = .failed(.busy)
                scheduleRetry(after: seconds)
            case .unreachable:
                status = .failed(.unreachable)
            case .cancelled:
                status = .idle
            case .host(let code, let message):
                status = .failed(.other("\(code): \(message)"))
            case .replica(let message):
                status = .failed(.other(message))
            }
        }
    }

    /// Downloads the offline size of every cover the library uses, in the
    /// background: pull to refresh doesn't wait for it. A newer sync restarts
    /// it; what's already on disk isn't fetched again.
    private func prefetchArtwork() {
        prefetch?.cancel()
        artworkComplete = false
        let replica = replica
        let artwork = artwork
        prefetch = Task { [weak self] in
            let started = ContinuousClock.now
            guard let hashes = try? await ReplicaWorker.background.run({ try Self.coverHashes(replica) }) else {
                return
            }
            let complete = await artwork.prefetch(hashes) { done, total in
                self?.artworkProgress = ArtworkProgress(done: done, total: total)
            }
            guard let self, !Task.isCancelled else { return }
            artworkProgress = nil
            artworkComplete = complete
            Self.log.info("artwork: \(hashes.count, privacy: .public) covers, complete \(complete, privacy: .public), in \(ContinuousClock.now - started, privacy: .public)")
        }
    }

    /// Every distinct cover hash in the replica: album fronts and tracks' own.
    private nonisolated static func coverHashes(_ replica: Replica) throws -> Set<String> {
        var hashes = Set(try replica.albums().compactMap(\.frontArtwork))
        for track in try replica.tracks() {
            if let hash = track.frontArtwork { hashes.insert(hash) }
        }
        return hashes
    }

    private static let log = Logger(subsystem: "com.spiralpowered.music", category: "artwork")

    private func scheduleRetry(after seconds: TimeInterval) {
        retry = Task { [weak self] in
            try? await Task.sleep(for: .seconds(seconds))
            guard !Task.isCancelled else { return }
            await self?.sync()
        }
    }

    /// Stops syncing and listening. The replica closes once nothing holds it.
    func close() {
        closed = true
        retry?.cancel()
        prefetch?.cancel()
        artworkProgress = nil
        library.stop()
        Task { await engine.cancel() }
    }
}
