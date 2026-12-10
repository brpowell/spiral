import Foundation

/// Where downloaded audio lives: `Application Support/Downloads`, excluded
/// from iCloud backup (the host can always send the files again) and never
/// in Caches, which iOS may empty while the phone is offline.
///
/// Files the replica holds sit at the top level under the names it records.
/// `Incoming` holds finished downloads not yet recorded, each in a folder
/// with a sidecar naming its track: iOS may deliver one to a relaunched app
/// before the replica is open.
struct DownloadFolder: Sendable {
    let root: URL

    static let standard = DownloadFolder(
        root: URL.applicationSupportDirectory.appending(path: "Downloads", directoryHint: .isDirectory))

    var incoming: URL { root.appending(path: "Incoming", directoryHint: .isDirectory) }

    /// The held file with this name.
    func file(_ name: String) -> URL {
        root.appending(path: name, directoryHint: .notDirectory)
    }

    /// Creates both folders, excluded from backups.
    func prepare() throws {
        try FileManager.default.createDirectory(at: incoming, withIntermediateDirectories: true)
        var excluded = URLResourceValues()
        excluded.isExcludedFromBackup = true
        var root = root
        try root.setResourceValues(excluded)
    }

    /// The names of the files at the top level (the held files, and any left
    /// behind by a crash between recording and deleting).
    func fileNames() -> [String] {
        let names = (try? FileManager.default.contentsOfDirectory(atPath: root.path(percentEncoded: false))) ?? []
        return names.filter { $0 != "Incoming" }
    }

    func exists(_ name: String) -> Bool {
        FileManager.default.fileExists(atPath: file(name).path(percentEncoded: false))
    }

    func size(_ url: URL) -> UInt64? {
        (try? FileManager.default.attributesOfItem(atPath: url.path(percentEncoded: false))[.size] as? NSNumber)?
            .uint64Value
    }

    func remove(_ name: String) {
        try? FileManager.default.removeItem(at: file(name))
    }

    /// Deletes everything: the user forgot the host.
    func delete() {
        try? FileManager.default.removeItem(at: root)
    }

    /// Bytes free for downloads on the volume, as iOS counts it for files the
    /// user asked for, or nil if it can't say.
    func freeBytes() -> UInt64? {
        let values = try? URL.applicationSupportDirectory
            .resourceValues(forKeys: [.volumeAvailableCapacityForImportantUsageKey])
        return values?.volumeAvailableCapacityForImportantUsage.flatMap { $0 >= 0 ? UInt64($0) : nil }
    }

    /// The size of the volume downloads are on, in bytes, or nil if iOS can't
    /// say.
    func totalBytes() -> UInt64? {
        let values = try? URL.applicationSupportDirectory.resourceValues(forKeys: [.volumeTotalCapacityKey])
        return values?.volumeTotalCapacity.flatMap { $0 > 0 ? UInt64($0) : nil }
    }

    // MARK: Incoming

    /// What a finished download is for, saved beside it in its folder in
    /// `Incoming` as `arrival.json`.
    struct Arrival: Codable, Equatable, Sendable {
        let trackId: String
        let audioVersion: String
        /// The pairing it was downloaded for. Another pairing's file is deleted.
        let replicaId: String
        let fileName: String
    }

    private static let staging = ".staging-"

    /// Moves a finished download into `Incoming/<file name>/` with its
    /// sidecar. Must run before the background session's delegate call
    /// returns, since iOS deletes `location` then. Both are written in a
    /// hidden staging folder renamed into place in one step, so the engine,
    /// which may be reading `Incoming` at the same time, never sees half.
    func receive(_ location: URL, as arrival: Arrival) throws {
        let manager = FileManager.default
        try manager.createDirectory(at: incoming, withIntermediateDirectories: true)
        let staging = incoming.appending(path: Self.staging + arrival.fileName, directoryHint: .isDirectory)
        try? manager.removeItem(at: staging)
        do {
            try manager.createDirectory(at: staging, withIntermediateDirectories: false)
            try manager.moveItem(at: location, to: staging.appending(path: arrival.fileName))
            try JSONEncoder().encode(arrival).write(to: staging.appending(path: "arrival.json"))
            try manager.moveItem(at: staging, to: entry(arrival.fileName))
        } catch {
            try? manager.removeItem(at: staging)
            throw error
        }
    }

    /// The downloads waiting in `Incoming`. An entry without a readable
    /// sidecar or file is deleted, and so is a staging folder a crash left
    /// behind (one older than a minute: a newer one may still be filling).
    func arrivals() -> [Arrival] {
        let manager = FileManager.default
        let names = (try? manager.contentsOfDirectory(atPath: incoming.path(percentEncoded: false))) ?? []
        var found: [Arrival] = []
        for name in names {
            let url = incoming.appending(path: name)
            if name.hasPrefix(Self.staging) {
                let modified = (try? url.resourceValues(forKeys: [.contentModificationDateKey]))?.contentModificationDate
                if let modified, modified < Date(timeIntervalSinceNow: -60) { try? manager.removeItem(at: url) }
                continue
            }
            if let data = try? Data(contentsOf: url.appending(path: "arrival.json")),
               let arrival = try? JSONDecoder().decode(Arrival.self, from: data),
               arrival.fileName == name,
               manager.fileExists(atPath: url.appending(path: name).path(percentEncoded: false)) {
                found.append(arrival)
            } else {
                try? manager.removeItem(at: url)
            }
        }
        return found
    }

    /// Moves an arrival's file out of `Incoming` to the top level under its
    /// name and drops the rest. Returns the file's size.
    func accept(_ arrival: Arrival) throws -> UInt64 {
        let target = file(arrival.fileName)
        try? FileManager.default.removeItem(at: target)
        try FileManager.default.moveItem(at: entry(arrival.fileName).appending(path: arrival.fileName), to: target)
        discard(arrival.fileName)
        return size(target) ?? 0
    }

    /// Deletes an arrival.
    func discard(_ name: String) {
        try? FileManager.default.removeItem(at: entry(name))
    }

    private func entry(_ name: String) -> URL {
        incoming.appending(path: name, directoryHint: .isDirectory)
    }

    /// A new, unique file name for a download of a track: never one held
    /// before, so a replacement doesn't overwrite the file still playing.
    static func newFileName(extension ext: String) -> String {
        let safe = ext.allSatisfy { $0.isASCII && ($0.isLetter || $0.isNumber) } && (1...8).contains(ext.count)
        return UUID().uuidString.lowercased() + "." + (safe ? ext.lowercased() : "audio")
    }
}
