import Foundation
import OSLog
import SpiralCore

/// Where playback finds downloaded audio: the file the replica holds for a
/// track, whatever its audio version (an old file plays until its
/// replacement is recorded).
struct HeldFiles: Sendable {
    /// What looking a track up found.
    enum Lookup: Equatable {
        /// Held and on disk: play this file.
        case file(URL)
        /// Not held: stream it.
        case notHeld
        /// Held, but the file is gone. Recorded as missing, so it downloads
        /// again if still wanted; stream it meanwhile.
        case missing
    }

    let replica: Replica
    let folder: DownloadFolder

    /// `lookup` on the replica's queue, off the main actor: a replica write
    /// (a snapshot being applied) would otherwise hold up the UI.
    func resolve(_ trackId: String, on worker: ReplicaWorker = .shared) async -> Lookup {
        (try? await worker.run { lookup(trackId) }) ?? .notHeld
    }

    /// Reads the replica, and writes to it for a missing file: call it off
    /// the main actor (`resolve`).
    func lookup(_ trackId: String) -> Lookup {
        guard let held = try? replica.heldFile(trackId: trackId) else { return .notHeld }
        if folder.exists(held.fileName) { return .file(folder.file(held.fileName)) }
        Logger(subsystem: "com.spiralpowered.music", category: "downloads")
            .error("downloads: \(held.fileName, privacy: .public) for \(trackId, privacy: .public) is missing")
        _ = try? replica.recordMissing(trackId: trackId)
        return .missing
    }
}
