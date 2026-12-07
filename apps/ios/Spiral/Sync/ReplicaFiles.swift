import CryptoKit
import Foundation
import SpiralCore

/// Where replicas live: `Application Support/Replica/library-<device id>.sqlite`,
/// with SQLite's `-wal` and `-shm` beside it. The folder is excluded from
/// backups, since a snapshot from the host can always rebuild it.
///
/// Each pairing has its own file. A replica can still be applying or reading
/// when the user forgets the host or pairs again, and SQLite removes its
/// `-wal` and `-shm` by path when it closes; with one shared path it would
/// remove the new replica's. Removing another pairing's files only unlinks
/// them, so a replica still open on them carries on and closes cleanly.
struct ReplicaFiles: Sendable {
    let folder: URL

    static let standard = ReplicaFiles(
        folder: URL.applicationSupportDirectory.appending(path: "Replica", directoryHint: .isDirectory))

    /// The replica of the pairing that gave this device `deviceId`.
    func database(for deviceId: String) -> URL {
        folder.appending(path: "library-\(Self.fileSafe(deviceId)).sqlite")
    }

    /// Opens the replica of `deviceId`, creating the folder (excluded from
    /// backups) and removing other pairings' files first.
    func open(for deviceId: String) throws -> Replica {
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        var excluded = URLResourceValues()
        excluded.isExcludedFromBackup = true
        var folder = folder
        try folder.setResourceValues(excluded)
        let database = database(for: deviceId)
        removeAll(except: database.lastPathComponent)
        return try Replica.open(path: database.path(percentEncoded: false))
    }

    /// Deletes every replica and the folder: the user forgot the host.
    func delete() {
        try? FileManager.default.removeItem(at: folder)
    }

    private func removeAll(except database: String) {
        let names = (try? FileManager.default.contentsOfDirectory(atPath: folder.path(percentEncoded: false))) ?? []
        for name in names where !name.hasPrefix(database) {
            try? FileManager.default.removeItem(at: folder.appending(path: name))
        }
    }

    /// The id as is when it's a plain one (the host's are UUIDs), else its
    /// SHA-256, so it can't name another path.
    static func fileSafe(_ id: String) -> String {
        if (1...64).contains(id.count),
           id.allSatisfy({ $0.isASCII && ($0.isLetter || $0.isNumber || $0 == "-" || $0 == "_") }) {
            return id
        }
        return SHA256.hash(data: Data(id.utf8)).map { String(format: "%02x", $0) }.joined()
    }
}
