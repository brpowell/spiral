import Foundation
import SpiralCore

/// Where the replica lives: `Application Support/Replica/library.sqlite`, with
/// SQLite's `-wal` and `-shm` beside it. The folder is excluded from backups,
/// since a snapshot from the host can always rebuild it.
struct ReplicaFiles: Sendable {
    let folder: URL

    static let standard = ReplicaFiles(
        folder: URL.applicationSupportDirectory.appending(path: "Replica", directoryHint: .isDirectory))

    var database: URL { folder.appending(path: "library.sqlite") }

    /// Opens the replica, creating the folder (excluded from backups) first.
    func open() throws -> Replica {
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        var excluded = URLResourceValues()
        excluded.isExcludedFromBackup = true
        var folder = folder
        try folder.setResourceValues(excluded)
        return try Replica.open(path: database.path(percentEncoded: false))
    }

    /// Deletes the replica and its folder: the user forgot the host.
    func delete() {
        try? FileManager.default.removeItem(at: folder)
    }
}
