import Foundation

/// When to reload the visualizer's web page after its web content process
/// dies (out of memory, a crash), and when to stop. A pack that kills the
/// process is stopped like one whose worker keeps failing.
///
/// Counted per visualizer (item and revision) for the whole time the app runs:
/// not reset by drawing, a new track, or the view going away and coming back,
/// since a pack can draw a frame before each crash.
struct VizCrashPolicy {
    /// Crashes within `window` that stop a visualizer.
    static let limitInWindow = 2
    static let window: TimeInterval = 60
    /// Crashes in all that stop a visualizer, however far apart.
    static let lifetimeLimit = 4

    enum Decision: Equatable {
        case reload
        case giveUp
    }

    private var crashes: [String: [Date]] = [:]

    /// The web process died while `key` was on show, at `now`.
    mutating func crashed(_ key: String, at now: Date) -> Decision {
        var times = crashes[key, default: []]
        times.append(now)
        crashes[key] = times
        let recent = times.filter { now.timeIntervalSince($0) < Self.window }
        return recent.count >= Self.limitInWindow || times.count >= Self.lifetimeLimit ? .giveUp : .reload
    }

    /// Whether `key` has crashed enough to stay stopped.
    func gaveUp(_ key: String) -> Bool {
        guard let times = crashes[key], let last = times.last else { return false }
        let recent = times.filter { last.timeIntervalSince($0) < Self.window }
        return recent.count >= Self.limitInWindow || times.count >= Self.lifetimeLimit
    }
}

extension VisualizerChoice {
    /// What the crash policy counts by.
    var crashKey: String { "\(itemId)@\(revision.map(String.init) ?? "builtin")" }
}
