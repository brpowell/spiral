import Foundation
import Observation
import OSLog
import SpiralCore

/// The lists the browse screens show.
struct LibraryLists: OptionSet, Sendable {
    let rawValue: Int

    static let tracks = LibraryLists(rawValue: 1 << 0)
    static let albums = LibraryLists(rawValue: 1 << 1)
    static let artists = LibraryLists(rawValue: 1 << 2)
    static let playlists = LibraryLists(rawValue: 1 << 3)
    static let all: LibraryLists = [.tracks, .albums, .artists, .playlists]

    /// The lists an apply touched. Albums and artists are grouped from tracks,
    /// so a track change reloads them; album covers come from track artwork.
    /// Lyrics, genre settings and artist art aren't shown yet.
    static func affected(by update: ReplicaUpdate) -> LibraryLists {
        if update.replaced { return .all }
        var lists: LibraryLists = []
        for entity in update.entities {
            switch entity {
            case .track: lists.formUnion([.tracks, .albums, .artists])
            case .trackArtwork: lists.formUnion([.tracks, .albums])
            case .playlist, .playlistTrack, .playlistArtwork: lists.insert(.playlists)
            case .artistArtwork: lists.insert(.artists)
            case .trackLyrics, .genreSetting: break
            }
        }
        return lists
    }
}

/// Hears the replica's applies and hands them to the main actor. The replica
/// calls it on the applying thread; it must not apply from here, and doesn't.
final class ReplicaRelay: ReplicaObserver {
    private let onChange: @Sendable (ReplicaUpdate) -> Void

    init(_ onChange: @escaping @Sendable (ReplicaUpdate) -> Void) {
        self.onChange = onChange
    }

    func replicaChanged(update: ReplicaUpdate) {
        onChange(update)
    }
}

/// The browse screens' data: the replica's lists, sorted for display. Reads
/// and sorting run on the replica worker, off the main actor; only the
/// finished lists are set here.
@MainActor
@Observable
final class LibraryModel {
    private(set) var albums: [AlbumInfo] = []
    private(set) var artists: [ArtistInfo] = []
    private(set) var playlists: [PlaylistInfo] = []
    /// Every track, sorted by title.
    private(set) var songs: [TrackInfo] = []
    private(set) var tracksById: [String: TrackInfo] = [:]
    private(set) var albumsByKey: [String: AlbumInfo] = [:]
    /// Whether the replica has a library in it yet.
    private(set) var hasLibrary = false
    private(set) var readError: String?

    /// Told when an apply changed tracks: download statuses follow the catalog.
    var onTracksChanged: (() -> Void)?

    var artistMode: ArtistMode = .discography {
        didSet { if artistMode != oldValue { reload(.artists) } }
    }

    private let replica: Replica
    private let worker: ReplicaWorker
    /// Bumped per list on each reload, so a slow read never overwrites a newer one.
    private var generation: [Int: Int] = [:]
    private static let log = Logger(subsystem: "com.spiralpowered.music", category: "library")

    init(replica: Replica, worker: ReplicaWorker = .shared) {
        self.replica = replica
        self.worker = worker
    }

    /// Starts listening to the replica and reads everything once.
    func start() {
        replica.setObserver(observer: ReplicaRelay { [weak self] update in
            Task { @MainActor in self?.replicaChanged(update) }
        })
        reload(.all)
    }

    func stop() {
        replica.setObserver(observer: nil)
    }

    func replicaChanged(_ update: ReplicaUpdate) {
        let lists = LibraryLists.affected(by: update)
        reload(lists)
        if lists.contains(.tracks) { onTracksChanged?() }
    }

    /// A track's own front image, else its album's.
    func artwork(for track: TrackInfo) -> String? {
        track.frontArtwork ?? albumsByKey[track.albumKey]?.frontArtwork
    }

    func tracks(_ ids: [String]) -> [TrackInfo] {
        ids.compactMap { tracksById[$0] }
    }

    func reload(_ lists: LibraryLists) {
        let replica = self.replica
        guard !lists.isEmpty else { return }
        // Cheap, so the lists show as each is ready instead of after the slowest.
        load(Self.cursorKey) { try replica.cursor() != nil } apply: { hasLibrary in
            self.hasLibrary = hasLibrary
        }
        if lists.contains(.tracks) {
            load(.tracks) { LibrarySort.tracks(try replica.tracks()) } apply: { tracks in
                self.songs = tracks
                self.tracksById = Dictionary(tracks.map { ($0.id, $0) }, uniquingKeysWith: { a, _ in a })
            }
        }
        if lists.contains(.albums) {
            load(.albums) { LibrarySort.albums(try replica.albums()) } apply: { albums in
                self.albums = albums
                self.albumsByKey = Dictionary(albums.map { ($0.key, $0) }, uniquingKeysWith: { a, _ in a })
            }
        }
        if lists.contains(.artists) {
            let mode = artistMode
            load(.artists) { LibrarySort.artists(try replica.artists(mode: mode)) } apply: { artists in
                self.artists = artists
            }
        }
        if lists.contains(.playlists) {
            // Kept in the host's order (its sidebar position), not re-sorted.
            load(.playlists) { try replica.playlists() } apply: { playlists in
                self.playlists = playlists
            }
        }
    }

    /// Not a list: the generation slot of the "has a library" read.
    private static let cursorKey = LibraryLists(rawValue: 1 << 10)

    private func load<T: Sendable>(
        _ list: LibraryLists,
        read: @escaping @Sendable () throws -> T,
        apply: @escaping @MainActor (T) -> Void
    ) {
        let key = list.rawValue
        let mine = (generation[key] ?? 0) + 1
        generation[key] = mine
        let worker = self.worker
        Task {
            do {
                let started = ContinuousClock.now
                let value = try await worker.run(read)
                guard generation[key] == mine else { return }
                apply(value)
                Self.log.info("library: read and sorted list \(key) in \(ContinuousClock.now - started, privacy: .public)")
                readError = nil
            } catch {
                readError = Self.readMessage(error)
            }
        }
    }

    /// What the user sees when a list can't be read.
    nonisolated static func readMessage(_ error: any Error) -> String {
        if case .replica(let message)? = error as? SyncError {
            return String(localized: "The library on this phone couldn't be read: \(message)")
        }
        return String(localized: "The library on this phone couldn't be read.")
    }
}
