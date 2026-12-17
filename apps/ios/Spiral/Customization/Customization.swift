import Foundation
import Observation
import OSLog
import SpiralCore

/// What customization needs from the host, so tests can stand one in.
protocol CustomizationHost: Sendable {
    /// `GET /v1/customization`: the body and its `ETag`, or nil for 304.
    func customization(ifNoneMatch etag: String?) async throws(TransportError) -> (body: Data, etag: String?)?
    /// `PUT /v1/devices/self/customization/status`.
    func reportCustomization(_ body: Data) async throws(TransportError)
    /// `GET /v1/files/{sha256}`: a file a slot names. The cache checks it.
    func customizationFile(sha256: String) async throws(TransportError) -> Data
}

/// What the paired computer says to show here, kept in the Rust
/// `CustomizationCache` so it applies at launch before the host answers.
/// `theme` is the host's, once Rust has checked it, or Sprig Dark;
/// `visualizer` is the host's, once Rust has checked its layers and its files
/// are here, or the built-in bars.
///
/// Swift fetches and hands the bytes over; it never reads them. Rust decides
/// what is kept, what is shown and what the status report says.
@MainActor
@Observable
final class Customization {
    private(set) var theme: Theme
    private(set) var visualizer: VisualizerChoice

    private let cache: CustomizationCache?
    @ObservationIgnored private let host: any CustomizationHost
    @ObservationIgnored private var etag: String?
    /// The last status sent, so an unchanged one isn't sent again.
    @ObservationIgnored private var reported: String?
    /// How the host's visualizer went, for the status report.
    @ObservationIgnored private var visualizerReport: SlotReport?
    /// The host visualizer that failed while it ran, by item and revision. It
    /// isn't shown again until the host sends something else.
    @ObservationIgnored private var failedVisualizer: (itemId: String, revision: UInt64)?
    @ObservationIgnored private var refreshing: Task<Void, Never>?

    /// What this app renders, for the hello and the cache: themes, in any
    /// font a theme may name, and visualizers.
    nonisolated static let capabilities = DeviceCapabilities(
        kinds: ["theme": [1], "visualizer": [1]], fonts: Typeface.fontIds)

    /// Where the cache lives: `Application Support/Customization`, out of
    /// backups. One pairing's at a time.
    nonisolated static let folder = URL.applicationSupportDirectory.appending(path: "Customization", directoryHint: .isDirectory)

    init(host: any CustomizationHost, folder: URL = Customization.folder) {
        self.host = host
        let cache = Self.open(folder)
        self.cache = cache
        theme = Theme(cache?.appearance() ?? builtinTheme())
        visualizer = .builtIn
        (visualizer, visualizerReport) = chooseVisualizer()
    }

    /// Asks the host what to show, stores it, and says how showing it went.
    /// Joins a refresh already under way. Errors leave what's shown as it is.
    func refresh() async {
        if let refreshing {
            await refreshing.value
            return
        }
        let task = Task { await fetch() }
        refreshing = task
        await task.value
        refreshing = nil
    }

    private func fetch() async {
        guard let cache else { return }
        let answer: (body: Data, etag: String?)?
        do {
            answer = try await host.customization(ifNoneMatch: etag)
        } catch {
            // 404 is a host that shows devices nothing; the rest, try next sync.
            Self.log.info("customization: \(String(describing: error), privacy: .public)")
            return
        }
        if let answer {
            do {
                let state = try cache.storeResponseJson(json: answer.body)
                etag = answer.etag
                Self.log.info("customization: revision \(state.revision ?? 0, privacy: .public)")
            } catch {
                Self.log.error("customization: \(String(describing: error), privacy: .public)")
                return
            }
        }
        await downloadMissing(cache)
        let shown = cache.appearance()
        theme = Theme(shown)
        (visualizer, visualizerReport) = chooseVisualizer()
        await report(shown.report)
    }

    /// Fetches the files the latest answer names that the cache lacks. Rust
    /// checks each one's size and hash and keeps only what matches.
    private func downloadMissing(_ cache: CustomizationCache) async {
        for wanted in cache.state().missing {
            let download: SpiralCore.FileDownload
            do {
                download = try cache.beginDownload(sha256: wanted.sha256)
            } catch {
                Self.log.info("customization file: \(String(describing: error), privacy: .public)")
                continue
            }
            do {
                let data = try await host.customizationFile(sha256: wanted.sha256)
                var offset = 0
                while offset < data.count {
                    let end = min(offset + 1 << 20, data.count)
                    try download.write(chunk: data.subdata(in: offset..<end))
                    offset = end
                }
                _ = try download.finish()
            } catch {
                download.cancel()
                Self.log.info("customization file: \(String(describing: error), privacy: .public)")
            }
        }
    }

    /// The visualizer to show, and what to report about the host's.
    private func chooseVisualizer() -> (VisualizerChoice, SlotReport?) {
        guard let slot = cache?.state().slots.first(where: { $0.slot == "visualizer" }) else {
            return (.builtIn, nil)
        }
        let fallback = { (detail: String) in
            (VisualizerChoice.builtIn, SlotReport(slot: slot.slot, itemId: slot.itemId, state: .fallback, detail: detail))
        }
        if let failed = failedVisualizer, failed.itemId == slot.itemId, failed.revision == slot.revision {
            return (.builtIn, visualizerReport)
        }
        do {
            let choice = try VisualizerChoice(slot: slot)
            return (choice, SlotReport(slot: slot.slot, itemId: slot.itemId, state: .shown, detail: nil))
        } catch {
            return fallback(String(describing: error))
        }
    }

    /// The host's visualizer kept failing while it ran: show the built-in one
    /// until the host sends another, and say why.
    func visualizerFailed(reason: String) {
        guard visualizer.fromHost, let revision = visualizer.revision else { return }
        failedVisualizer = (visualizer.itemId, revision)
        visualizerReport = SlotReport(
            slot: "visualizer", itemId: visualizer.itemId, state: .failed,
            detail: "stopped: \(reason.prefix(200))")
        visualizer = .builtIn
        let theme = cache?.appearance().report
        Task { await report(theme) }
    }

    /// Tells the host how the theme and the visualizer went, when that changed.
    private func report(_ themeReport: SlotReport?) async {
        guard let revision = cache?.state().revision else { return }
        let slots = [themeReport, visualizerReport].compactMap { $0 }
        guard !slots.isEmpty else { return }
        let body = customizationStatusJson(revision: revision, slots: slots)
        guard body != reported else { return }
        do {
            try await host.reportCustomization(Data(body.utf8))
            reported = body
        } catch {
            Self.log.info("customization status: \(String(describing: error), privacy: .public)")
        }
    }

    /// The cache, or nil if its folder can't be made: then the built-in
    /// theme, as before pairing.
    private static func open(_ folder: URL) -> CustomizationCache? {
        do {
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
            var excluded = URLResourceValues()
            excluded.isExcludedFromBackup = true
            var folder = folder
            try folder.setResourceValues(excluded)
            return try CustomizationCache.open(dir: folder.path(percentEncoded: false), capabilities: capabilities)
        } catch {
            log.error("customization cache: \(String(describing: error), privacy: .public)")
            return nil
        }
    }

    /// Deletes the cache: the user forgot the host.
    nonisolated static func deleteAll(folder: URL = Customization.folder) {
        try? FileManager.default.removeItem(at: folder)
    }

    private static let log = Logger(subsystem: "com.spiralpowered.music", category: "customization")
}
