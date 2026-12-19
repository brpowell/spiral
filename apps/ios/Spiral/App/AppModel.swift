import Foundation
import Observation

/// The app's top level: pairing, and the library session of the saved host.
@MainActor
@Observable
final class AppModel {
    let pairing: PairingModel
    let welcome: WelcomeFlow
    private(set) var session: LibrarySession?
    /// The host refused this device's token. The replica stays (browsable
    /// offline) until the user forgets the host.
    private(set) var removed = false
    private(set) var openError: String?

    /// The theme to draw in: the paired computer's, else the built-in one.
    var theme: Theme { session?.customization.theme ?? .builtIn }

    private let files: ReplicaFiles
    /// The app is on screen, so its session keeps the live channel open.
    private var isForeground = false
    /// Deleting the last pairing's downloads, once its engine has stopped.
    /// A new pairing's downloads wait for it.
    private var downloadsCleanup: Task<Void, Never>?

    init(pairing: PairingModel = PairingModel(), files: ReplicaFiles = .standard) {
        self.pairing = pairing
        self.files = files
        welcome = WelcomeFlow(isPaired: pairing.saved != nil)
        pairing.onSavedChange = { [weak self] host in self?.savedHostChanged(host) }
        pairing.onHostSeen = { [weak self] in self?.session?.live.nudge() }
        savedHostChanged(pairing.saved)
    }

    /// The app came to the foreground (and at launch).
    func becameActive() {
        isForeground = true
        guard let session, !removed else { return }
        // Seeing the host appear on the network is a cue to reconnect.
        pairing.startBrowsing()
        session.live.isForeground = true
        session.live.nudge()
        Task { await session.sync() }
    }

    /// The app left the screen. Music may still be playing.
    func enteredBackground() {
        isForeground = false
        session?.live.isForeground = false
    }

    /// Background app refresh: sync, which runs the downloads after it.
    func refresh() async {
        guard let session, !removed else { return }
        await session.sync()
    }

    private func savedHostChanged(_ host: SavedHost?) {
        guard let host else {
            forgetLibrary()
            return
        }
        // The same pairing with new addresses or a new token. Pairing again
        // (even with the same computer, which keeps the device id) is a new
        // replica.
        if let session, session.host.replicaId == host.replicaId,
           session.host.addresses.pin == host.addresses.pin {
            session.update(host)
            return
        }
        // A new pairing: whatever was there belonged to the old one.
        if session != nil { forgetLibrary() }
        do {
            let replica = try files.open(for: host.replicaId)
            let session = LibrarySession(host: host, replica: replica, after: downloadsCleanup)
            session.onRemoved = { [weak self] in self?.hostRemoved() }
            self.session = session
            session.live.isForeground = isForeground
            removed = false
            openError = nil
            Task { await session.sync() }
        } catch {
            openError = String(localized: "The library on this phone couldn't be opened: \(String(describing: error))")
        }
    }

    func dismissOpenError() {
        openError = nil
    }

    private func hostRemoved() {
        removed = true
        pairing.showRemoved()
    }

    /// The host is forgotten: stop, then delete the replica, cached artwork
    /// and the last sync time.
    private func forgetLibrary() {
        let closing = session?.close()
        session = nil
        removed = false
        files.delete()
        ArtworkStore.deleteAll()
        Customization.deleteAll()
        BackgroundDownloads.shared.onEvent = nil
        BackgroundDownloads.shared.onProgress = nil
        let previous = downloadsCleanup
        downloadsCleanup = Task {
            await previous?.value
            // The engine first: a pass still running could recreate the
            // folder or start a download after these.
            await closing?.value
            await BackgroundDownloads.shared.cancelAll()
            DownloadFolder.standard.delete()
            ETagStore().removeAll()
        }
        UserDefaults.standard.removeObject(forKey: LibrarySession.lastSyncedKey)
    }
}
