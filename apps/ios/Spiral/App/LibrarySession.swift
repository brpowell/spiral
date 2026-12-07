import Foundation
import Observation
import SpiralCore

/// Where syncing stands, for the toolbar.
enum SyncStatus: Equatable {
    case idle
    case syncing
    case failed(SyncFailure)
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
    let library: LibraryModel
    let artwork: ArtworkStore

    /// Called once the host refuses the token.
    var onRemoved: (() -> Void)?

    private let transport: HostTransport
    private let engine: SyncEngine
    private var retry: Task<Void, Never>?
    private var closed = false

    static let lastSyncedKey = "lastSynced"

    init(host: SavedHost, replica: Replica) {
        self.host = host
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
            _ = try await engine.sync()
            guard !closed else { return }
            status = .idle
            lastSynced = .now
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
        library.stop()
        Task { await engine.cancel() }
    }
}
