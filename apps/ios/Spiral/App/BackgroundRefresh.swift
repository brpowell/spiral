import BackgroundTasks
import OSLog

/// Background app refresh: iOS runs it when it sees fit, so nothing counts
/// on it. Each run syncs, which runs the downloads after it.
enum BackgroundRefresh {
    static let identifier = "com.spiralpowered.music.refresh"

    private static let log = Logger(subsystem: "com.spiralpowered.music", category: "sync")

    /// Registers the handler. Must run before launch finishes.
    static func register(_ work: @escaping @MainActor @Sendable () async -> Void) {
        BGTaskScheduler.shared.register(forTaskWithIdentifier: identifier, using: .main) { task in
            schedule()
            nonisolated(unsafe) let task = task
            let run = Task { @MainActor in
                await work()
                task.setTaskCompleted(success: true)
            }
            task.expirationHandler = { run.cancel() }
        }
    }

    /// Asks for the next run, no sooner than in an hour.
    static func schedule() {
        let request = BGAppRefreshTaskRequest(identifier: identifier)
        request.earliestBeginDate = Date(timeIntervalSinceNow: 60 * 60)
        do {
            try BGTaskScheduler.shared.submit(request)
        } catch {
            log.info("refresh: not scheduled: \(String(describing: error), privacy: .public)")
        }
    }
}
