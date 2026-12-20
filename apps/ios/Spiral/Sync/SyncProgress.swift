import Foundation

/// How far along everything a sync does is: the catalog, its covers and the
/// downloads, as one percentage for the host to show. Each counts for about
/// the bytes it takes, so many small covers don't hide a few big downloads.
struct SyncProgress {
    /// What is under way now; nil for what isn't.
    struct Work: Equatable {
        /// 0 to 1.
        var catalog: Double?
        var covers: ArtworkProgress?
        var downloads: DownloadBatch.Progress?
    }

    private static let catalogBytes = 2_000_000.0
    private static let coverBytes = 100_000.0

    private struct Part {
        var done = 0.0
        var total = 0.0

        mutating func finish() { done = total }
    }

    private var catalog = Part()
    private var covers = Part()
    private var downloads = Part()
    private var last = (percent: 0, total: 0.0)

    /// The percentage with `work` under way: 0 to 99, or nil once none is.
    /// What ended counts as done until everything has. It only goes down
    /// when there turns out to be more to do.
    mutating func update(_ work: Work) -> Int? {
        guard work != Work() else {
            self = SyncProgress()
            return nil
        }
        if let done = work.catalog {
            catalog = Part(done: done * Self.catalogBytes, total: Self.catalogBytes)
        } else {
            catalog.finish()
        }
        if let progress = work.covers {
            covers = Part(
                done: Double(progress.done) * Self.coverBytes,
                total: Double(progress.total) * Self.coverBytes)
        } else {
            covers.finish()
        }
        if let progress = work.downloads {
            downloads = Part(done: Double(progress.done), total: Double(progress.total))
        } else {
            downloads.finish()
        }
        let total = catalog.total + covers.total + downloads.total
        let done = catalog.done + covers.done + downloads.done
        var percent = total > 0 ? min(Int(100 * done / total), 99) : 0
        if total <= last.total { percent = max(percent, last.percent) }
        last = (percent, total)
        return percent
    }
}

/// The downloads since they last started: those done and those to go, so
/// their progress is of them all rather than of what's left.
struct DownloadBatch: Equatable {
    struct Progress: Equatable {
        var done: UInt64
        var total: UInt64
    }

    /// For a track whose size the host hasn't measured.
    static let typicalBytes: UInt64 = 10_000_000

    private var sizes: [String: UInt64] = [:]
    private var finished: Set<String> = []

    /// `queue`: the tracks to download and their sizes. One that left it was
    /// downloaded, if `downloaded` says so, or isn't wanted any more.
    mutating func update(queue: [(id: String, bytes: UInt64?)], downloaded: (String) -> Bool) {
        let queued = Set(queue.map(\.id))
        for id in sizes.keys where !queued.contains(id) {
            if downloaded(id) {
                finished.insert(id)
            } else {
                sizes[id] = nil
                finished.remove(id)
            }
        }
        for item in queue {
            sizes[item.id] = item.bytes ?? Self.typicalBytes
            finished.remove(item.id)
        }
    }

    /// `written`: the bytes so far of the downloads in flight.
    func progress(written: (String) -> UInt64) -> Progress {
        var progress = Progress(done: 0, total: 0)
        for (id, bytes) in sizes {
            progress.total += bytes
            progress.done += finished.contains(id) ? bytes : min(written(id), bytes)
        }
        return progress
    }
}
