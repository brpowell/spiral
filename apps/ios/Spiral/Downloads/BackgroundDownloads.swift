import Foundation
import OSLog
import UniformTypeIdentifiers

/// One audio file to download.
struct FileDownload: Codable, Equatable, Sendable {
    let trackId: String
    let audioVersion: String
    /// The pairing it is for: a finished file for another one is deleted.
    let replicaId: String
}

/// What the download engine needs of the files in flight, so tests can stand
/// in for the background session.
protocol FileDownloading: Sendable {
    /// The downloads in flight (queued, running or waiting to retry).
    func inFlight() async -> [FileDownload]
    /// Starts downloading `GET /v1/tracks/{id}/audio` from `base` with the token.
    func start(_ download: FileDownload, base: URL, token: String) async
    /// Cancels every download in flight for these tracks.
    func cancel(trackIds: Set<String>) async
    /// Cancels every download from an address other than `base`.
    func cancel(notAt base: URL) async
}

/// Audio downloads on a background `URLSession`, so they carry on while the
/// app is suspended and iOS relaunches the app to hand over the files.
///
/// The host's key is checked here as in `PinningDelegate`: SHA-256 of the
/// leaf's SPKI against the saved pin, never system trust. The pin is read
/// from the Keychain (readable after first unlock) at each challenge, so a
/// relaunched app checks it before anything else has started, and no pin
/// (the host was forgotten) refuses every connection.
///
/// Finished files go to `DownloadFolder.incoming` with a sidecar; the engine
/// records them. Wi-Fi only unless the user turned on "Download over
/// Cellular" (`DownloadSettings`): each request carries the setting in its
/// `allowsCellularAccess` and `allowsExpensiveNetworkAccess`, read when it
/// starts. Low Data Mode is always respected.
final class BackgroundDownloads: NSObject, FileDownloading, URLSessionDownloadDelegate, @unchecked Sendable {
    static let identifier = "com.spiralpowered.music.downloads"

    /// Made at launch by the app delegate, before iOS delivers any event.
    static let shared = BackgroundDownloads(
        identifier: identifier, folder: .standard, pin: { HostKeychain().load()?.addresses.pin },
        overCellular: { DownloadSettings().overCellular })

    private let folder: DownloadFolder
    private let pin: @Sendable () -> Data?
    private let overCellular: @Sendable () -> Bool
    /// The last progress told per task, so it's told at most once a percent.
    private var reported: [Int: Int] = [:]
    private var _onProgress: (@Sendable (DownloadProgress) -> Void)?
    private let lock = NSLock()
    private var session: URLSession!
    private var _otherKeys = 0
    /// From `handleEventsForBackgroundURLSession`: called once every event
    /// is delivered and handled.
    private var backgroundCompletion: (@Sendable () -> Void)?
    /// Told when a download finishes or fails, and when iOS has delivered
    /// every event of a background launch (with the completion to call once
    /// done with them).
    private var _onEvent: (@Sendable (Event) -> Void)?

    enum Event: Sendable {
        case finished(FileDownload)
        /// `cancelled`: this app cancelled it (no longer wanted), not a failure.
        case failed(FileDownload?, cancelled: Bool)
        case eventsDelivered
    }

    private let log = Logger(subsystem: "com.spiralpowered.music", category: "downloads")

    init(
        identifier: String, folder: DownloadFolder, pin: @escaping @Sendable () -> Data?,
        overCellular: @escaping @Sendable () -> Bool = { false }
    ) {
        self.folder = folder
        self.pin = pin
        self.overCellular = overCellular
        super.init()
        let config = URLSessionConfiguration.background(withIdentifier: identifier)
        // Each request says whether it may use cellular (the setting); the
        // session allows it so the request decides.
        config.allowsCellularAccess = true
        config.allowsExpensiveNetworkAccess = true
        config.allowsConstrainedNetworkAccess = false
        // Not discretionary: the user asked for these, and the app may be in
        // the foreground. iOS still schedules them when suspended.
        config.isDiscretionary = false
        config.sessionSendsLaunchEvents = true
        config.urlCache = nil
        config.httpCookieStorage = nil
        config.httpShouldSetCookies = false
        config.tlsMinimumSupportedProtocolVersion = .TLSv13
        config.tlsMaximumSupportedProtocolVersion = .TLSv13
        // Between packets; the whole file may take as long as it takes.
        config.timeoutIntervalForRequest = 60
        config.timeoutIntervalForResource = 24 * 60 * 60
        session = URLSession(configuration: config, delegate: self, delegateQueue: nil)
    }

    var onEvent: (@Sendable (Event) -> Void)? {
        get { lock.withLock { _onEvent } }
        set { lock.withLock { _onEvent = newValue } }
    }

    /// Told as a download writes, at most once per percent.
    var onProgress: (@Sendable (DownloadProgress) -> Void)? {
        get { lock.withLock { _onProgress } }
        set { lock.withLock { _onProgress = newValue } }
    }

    /// How many times a server presented a key other than the pinned one.
    var otherKeys: Int { lock.withLock { _otherKeys } }

    /// iOS relaunched the app (or woke it) for this session's events.
    func handleEvents(completion: @escaping @Sendable () -> Void) {
        lock.withLock { backgroundCompletion = completion }
        log.info("background events: relaunched or woken for the download session")
    }

    /// Calls the completion iOS gave for a background launch, if any, so it
    /// can suspend the app again (and take a new snapshot of its UI).
    func finishedHandlingEvents() {
        let completion = lock.withLock {
            let completion = backgroundCompletion
            backgroundCompletion = nil
            return completion
        }
        if let completion { DispatchQueue.main.async(execute: completion) }
    }

    // MARK: FileDownloading

    func inFlight() async -> [FileDownload] {
        await session.allTasks.compactMap { task in
            guard task.state == .running || task.state == .suspended else { return nil }
            return Self.download(of: task)
        }
    }

    func start(_ download: FileDownload, base: URL, token: String) async {
        start(download, base: base, token: token, earliest: nil)
    }

    /// Starts a download, optionally not before `earliest` (the spike uses
    /// it to start one after the app is gone).
    func start(_ download: FileDownload, base: URL, token: String, earliest: Date?) {
        let request = Self.request(for: download, base: base, token: token, overCellular: overCellular())
        let task = session.downloadTask(with: request)
        task.taskDescription = String(decoding: (try? JSONEncoder().encode(download)) ?? Data(), as: UTF8.self)
        if let earliest { task.earliestBeginDate = earliest }
        task.resume()
        log.info("download started: track \(download.trackId, privacy: .public) at \(download.audioVersion, privacy: .public)")
    }

    /// `GET /v1/tracks/{id}/audio` with the token, on cellular only if the
    /// user allows it.
    static func request(for download: FileDownload, base: URL, token: String, overCellular: Bool) -> URLRequest {
        var request = URLRequest(url: base.appending(path: "/v1/tracks/\(download.trackId)/audio"))
        request.httpMethod = "GET"
        request.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization")
        request.allowsCellularAccess = overCellular
        request.allowsExpensiveNetworkAccess = overCellular
        request.allowsConstrainedNetworkAccess = false
        return request
    }

    func cancel(trackIds: Set<String>) async {
        for task in await session.allTasks {
            if let download = Self.download(of: task), trackIds.contains(download.trackId) {
                cancel(task)
            }
        }
    }

    func cancel(notAt base: URL) async {
        for task in await session.allTasks {
            if let url = task.originalRequest?.url, url.host() != base.host() || url.port != base.port {
                cancel(task)
            }
        }
    }

    /// Cancels everything: the host was forgotten.
    func cancelAll() async {
        for task in await session.allTasks { cancel(task) }
    }

    private func cancel(_ task: URLSessionTask) {
        _ = lock.withLock { cancelled.insert(task.taskIdentifier) }
        task.cancel()
    }

    /// Tasks this app cancelled. A refused key also ends a task as
    /// cancelled, and that one is a failure.
    private var cancelled: Set<Int> = []

    private static func download(of task: URLSessionTask) -> FileDownload? {
        task.taskDescription.flatMap { try? JSONDecoder().decode(FileDownload.self, from: Data($0.utf8)) }
    }

    // MARK: URLSessionDelegate

    func urlSession(
        _ session: URLSession,
        didReceive challenge: URLAuthenticationChallenge,
        completionHandler: @escaping @Sendable (URLSession.AuthChallengeDisposition, URLCredential?) -> Void
    ) {
        let (disposition, credential) = answer(challenge)
        completionHandler(disposition, credential)
    }

    /// The same check as `PinningDelegate`, against the saved pin.
    func answer(_ challenge: URLAuthenticationChallenge) -> (URLSession.AuthChallengeDisposition, URLCredential?) {
        guard challenge.protectionSpace.authenticationMethod == NSURLAuthenticationMethodServerTrust,
              let trust = challenge.protectionSpace.serverTrust
        else { return (.cancelAuthenticationChallenge, nil) }
        guard let pin = pin(),
              let chain = SecTrustCopyCertificateChain(trust) as? [SecCertificate],
              let leaf = chain.first,
              let presented = SPKI.sha256(of: leaf),
              constantTimeEqual(presented, pin)
        else {
            lock.withLock { _otherKeys += 1 }
            log.error("download refused: the server's key isn't the pinned one")
            return (.cancelAuthenticationChallenge, nil)
        }
        log.info("download: pinned key ok")
        return (.useCredential, URLCredential(trust: trust))
    }

    func urlSession(
        _ session: URLSession,
        downloadTask: URLSessionDownloadTask,
        didWriteData bytesWritten: Int64,
        totalBytesWritten: Int64,
        totalBytesExpectedToWrite: Int64
    ) {
        guard let download = Self.download(of: downloadTask) else { return }
        let progress = DownloadProgress(
            trackId: download.trackId, written: totalBytesWritten,
            expected: totalBytesExpectedToWrite > 0 ? totalBytesExpectedToWrite : nil)
        let percent = Int((progress.fraction ?? 0) * 100)
        let tell = lock.withLock {
            guard reported[downloadTask.taskIdentifier] != percent else { return false }
            reported[downloadTask.taskIdentifier] = percent
            return true
        }
        if tell { onProgress?(progress) }
    }

    func urlSession(
        _ session: URLSession,
        downloadTask: URLSessionDownloadTask,
        didFinishDownloadingTo location: URL
    ) {
        guard let download = Self.download(of: downloadTask) else { return }
        guard let response = downloadTask.response as? HTTPURLResponse, response.statusCode == 200 else {
            let status = (downloadTask.response as? HTTPURLResponse)?.statusCode ?? 0
            log.error("download of \(download.trackId, privacy: .public) answered \(status)")
            // didCompleteWithError follows with no error: report the status there.
            lock.withLock { statuses[downloadTask.taskIdentifier] = status }
            return
        }
        let name = DownloadFolder.newFileName(extension: Self.fileExtension(response))
        do {
            try folder.receive(location, as: .init(
                trackId: download.trackId, audioVersion: download.audioVersion,
                replicaId: download.replicaId, fileName: name))
            log.info("download finished: track \(download.trackId, privacy: .public) as \(name, privacy: .public)")
        } catch {
            log.error("download of \(download.trackId, privacy: .public) couldn't be kept: \(String(describing: error), privacy: .public)")
            lock.withLock { statuses[downloadTask.taskIdentifier] = -1 }
        }
    }

    /// Statuses of finished tasks that didn't give a file, by task id.
    private var statuses: [Int: Int] = [:]

    func urlSession(_ session: URLSession, task: URLSessionTask, didCompleteWithError error: (any Error)?) {
        let download = Self.download(of: task)
        let (status, cancelled) = lock.withLock {
            reported[task.taskIdentifier] = nil
            return (statuses.removeValue(forKey: task.taskIdentifier), cancelled.remove(task.taskIdentifier) != nil)
        }
        if let error {
            log.error("download of \(download?.trackId ?? "?", privacy: .public) ended: \(String(describing: error), privacy: .public)")
            onEvent?(.failed(download, cancelled: cancelled))
        } else if status != nil {
            onEvent?(.failed(download, cancelled: false))
        } else if let download {
            onEvent?(.finished(download))
        }
    }

    func urlSessionDidFinishEvents(forBackgroundURLSession session: URLSession) {
        log.info("background events: all delivered")
        if let onEvent {
            onEvent(.eventsDelivered)
        } else {
            finishedHandlingEvents()
        }
    }

    /// The extension the file is saved with, so AVFoundation knows its type:
    /// from `Content-Type`, else the name the host suggests.
    static func fileExtension(_ response: HTTPURLResponse) -> String {
        if let mime = response.mimeType, mime != "application/octet-stream",
           let ext = UTType(mimeType: mime)?.preferredFilenameExtension {
            return ext
        }
        let suggested = (response.suggestedFilename as NSString?)?.pathExtension ?? ""
        return suggested.isEmpty ? "audio" : suggested
    }
}

/// How far one download has got.
struct DownloadProgress: Equatable, Sendable {
    let trackId: String
    let written: Int64
    /// The file's size, when the host sent it.
    let expected: Int64?

    /// 0 to 1; nil while the size isn't known.
    var fraction: Double? {
        guard let expected, expected > 0 else { return nil }
        return min(max(Double(written) / Double(expected), 0), 1)
    }
}

/// The user's download settings, in user defaults.
struct DownloadSettings: @unchecked Sendable {
    var defaults: UserDefaults = .standard

    static let overCellularKey = "downloadOverCellular"

    /// "Download over Cellular": off unless the user turns it on.
    var overCellular: Bool {
        get { defaults.bool(forKey: Self.overCellularKey) }
        nonmutating set { defaults.set(newValue, forKey: Self.overCellularKey) }
    }
}
