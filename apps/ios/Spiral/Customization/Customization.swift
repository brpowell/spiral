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
}

/// What the paired computer says to show here, kept in the Rust
/// `CustomizationCache` so it applies at launch before the host answers.
/// Only themes so far: `theme` is the host's, once Rust has checked it, or
/// Sprig Dark.
///
/// Swift fetches and hands the bytes over; it never reads them. Rust decides
/// what is kept, what is shown and what the status report says.
@MainActor
@Observable
final class Customization {
    private(set) var theme: Theme

    private let cache: CustomizationCache?
    @ObservationIgnored private let host: any CustomizationHost
    @ObservationIgnored private var etag: String?
    /// The last status sent, so an unchanged one isn't sent again.
    @ObservationIgnored private var reported: String?
    @ObservationIgnored private var refreshing: Task<Void, Never>?

    /// What this app renders, for the hello and the cache: themes, in any
    /// font a theme may name.
    nonisolated static let capabilities = DeviceCapabilities(kinds: ["theme": [1]], fonts: Typeface.fontIds)

    /// Where the cache lives: `Application Support/Customization`, out of
    /// backups. One pairing's at a time.
    nonisolated static let folder = URL.applicationSupportDirectory.appending(path: "Customization", directoryHint: .isDirectory)

    init(host: any CustomizationHost, folder: URL = Customization.folder) {
        self.host = host
        let cache = Self.open(folder)
        self.cache = cache
        theme = Theme(cache?.appearance() ?? builtinTheme())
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
        let shown = cache.appearance()
        theme = Theme(shown)
        await report(shown, revision: cache.state().revision)
    }

    /// Tells the host how the theme went, when that changed.
    private func report(_ shown: AppTheme, revision: UInt64?) async {
        guard let revision, let slot = shown.report else { return }
        let body = customizationStatusJson(revision: revision, slots: [slot])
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
