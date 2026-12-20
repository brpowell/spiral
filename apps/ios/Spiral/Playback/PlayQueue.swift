import SpiralCore

/// The tracks the player works through, in play order. A value: the player
/// keeps one and replaces it as it moves.
struct PlayQueue: Equatable {
    /// The tracks in the order they were given.
    let tracks: [TrackInfo]
    /// Play order, as indexes into `tracks`.
    private(set) var order: [Int]
    /// The place in `order` now playing.
    private(set) var position: Int
    let shuffled: Bool

    /// From `tracks`, starting at `start` (an index into `tracks`). Shuffled,
    /// the start plays first and the rest follow in random order; with no
    /// start, all of it is random. Nil for no tracks.
    init?(
        tracks: [TrackInfo], start: Int?, shuffled: Bool = false,
        using generator: inout some RandomNumberGenerator
    ) {
        guard !tracks.isEmpty else { return nil }
        let start = start.map { min(max($0, 0), tracks.count - 1) }
        self.tracks = tracks
        self.shuffled = shuffled
        if shuffled {
            var rest = Array(tracks.indices).filter { $0 != start }
            rest.shuffle(using: &generator)
            order = (start.map { [$0] } ?? []) + rest
            position = 0
        } else {
            order = Array(tracks.indices)
            position = start ?? 0
        }
    }

    init?(tracks: [TrackInfo], start: Int?, shuffled: Bool = false) {
        var generator = SystemRandomNumberGenerator()
        self.init(tracks: tracks, start: start, shuffled: shuffled, using: &generator)
    }

    var current: TrackInfo { tracks[order[position]] }

    /// The track after the current one, if any.
    var upNext: TrackInfo? {
        position + 1 < order.count ? tracks[order[position + 1]] : nil
    }

    /// The tracks after the current one, in play order.
    var upcoming: [TrackInfo] {
        order[(position + 1)...].map { tracks[$0] }
    }

    var hasNext: Bool { position + 1 < order.count }
    var hasPrevious: Bool { position > 0 }

    /// Moves to the next track. False at the end, where it stays.
    @discardableResult
    mutating func advance() -> Bool {
        guard hasNext else { return false }
        position += 1
        return true
    }

    /// Moves to the previous track. False at the start, where it stays.
    @discardableResult
    mutating func retreat() -> Bool {
        guard hasPrevious else { return false }
        position -= 1
        return true
    }

    /// Moves to `position` in play order, as when the player moved on to an
    /// item it had queued. False if there's no such place.
    @discardableResult
    mutating func move(to position: Int) -> Bool {
        guard order.indices.contains(position) else { return false }
        self.position = position
        return true
    }

    /// Previous restarts the track once it has played this long, as other
    /// players do; before that it goes to the track before.
    static let restartThreshold: Double = 3

    enum PreviousAction: Equatable {
        case restart
        case back
    }

    func previousAction(elapsed: Double) -> PreviousAction {
        elapsed >= Self.restartThreshold || !hasPrevious ? .restart : .back
    }
}
