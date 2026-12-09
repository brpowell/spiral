#if DEBUG
import Foundation
import OSLog
import SpiralCore

/// Debug builds only: edits the download plan from the environment at
/// launch, until PR 6 brings download controls. With `simctl launch`, pass
/// it as `SIMCTL_CHILD_SPIRAL_DEBUG_DOWNLOADS=<edit>`:
///
/// - `pin:<n>`: pin the first n tracks, in catalog order
/// - `auto`: switch auto-download on
/// - `off-keep` / `off-remove`: switch it off, keeping or removing downloads
/// - `exclude:<n>`: exclude the first n tracks
///
/// The edit goes through the replica like a tap would, so the next sync
/// PATCHes it to the host.
enum DownloadDebug {
    static func apply(to replica: Replica) {
        guard let value = ProcessInfo.processInfo.environment["SPIRAL_DEBUG_DOWNLOADS"] else { return }
        let log = Logger(subsystem: "com.spiralpowered.music", category: "downloads")
        let parts = value.split(separator: ":", maxSplits: 1).map(String.init)
        let count = parts.count > 1 ? Int(parts[1]) ?? 0 : 0
        func first() -> [String] {
            ((try? replica.tracks()) ?? []).map(\.id).sorted().prefix(count).map { $0 }
        }
        let edit: DownloadPlanEdit
        switch parts[0] {
        case "pin": edit = .pin(trackIds: first())
        case "exclude": edit = .exclude(trackIds: first())
        case "auto": edit = .switchOn(clearExclusions: false)
        case "off-keep": edit = .switchOff(keepDownloaded: true)
        case "off-remove": edit = .switchOff(keepDownloaded: false)
        default:
            log.error("debug: unknown SPIRAL_DEBUG_DOWNLOADS \(value, privacy: .public)")
            return
        }
        do {
            try replica.editDownloadPlan(edit: edit)
            log.info("debug: plan edit \(value, privacy: .public)")
        } catch {
            log.error("debug: plan edit failed: \(String(describing: error), privacy: .public)")
        }
    }
}
#endif
