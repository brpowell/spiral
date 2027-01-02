import Foundation
import SpiralCore

/// Times one play of a track: how long it was heard, leaving out pauses and
/// waits for data, and from when to when. Streamed and downloaded tracks are
/// timed the same. A value: the player keeps one for the track it's on.
struct ListenTimer {
    /// A moment on a clock nobody sets, for lengths, and on the wall clock.
    struct Moment {
        let uptime: Duration
        let date: Date

        private static let start = ContinuousClock.now
        static var now: Moment { Moment(uptime: start.duration(to: .now), date: .now) }
    }

    let trackId: String
    var duration: Double?
    /// When it was first heard.
    private var start: Date?
    /// When it was last heard, while it isn't now.
    private var end: Date?
    private var heard: Duration = .zero
    /// Since when it has been heard without a break.
    private var since: Duration?

    init(trackId: String, duration: Double?) {
        self.trackId = trackId
        self.duration = duration
    }

    var isHeard: Bool { since != nil }

    /// Sound started or stopped. Returns whether that's a change.
    @discardableResult
    mutating func setHeard(_ isHeard: Bool, at now: Moment = .now) -> Bool {
        guard isHeard != self.isHeard else { return false }
        if let since {
            heard += now.uptime - since
            self.since = nil
            end = now.date
        } else {
            since = now.uptime
            start = start ?? now.date
        }
        return true
    }

    /// The play so far; nil if nothing of it was heard. It ends when the
    /// track was last heard: a play left paused overnight is last night's.
    func listen(at now: Moment = .now) -> LocalListen? {
        guard let start else { return nil }
        let total = heard + (since.map { now.uptime - $0 } ?? .zero)
        return LocalListen(
            trackId: trackId,
            startedAtMs: Self.milliseconds(start),
            endedAtMs: Self.milliseconds(since == nil ? end ?? now.date : now.date),
            listenedSeconds: total / .seconds(1),
            trackDurationSeconds: duration)
    }

    private static func milliseconds(_ date: Date) -> Int64 {
        Int64((date.timeIntervalSince1970 * 1000).rounded())
    }
}
