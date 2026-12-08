import Foundation
import SpiralCore

/// Names to show for the groups Rust returns. A `nil` display field is the
/// unknown placeholder: show translated text, never the placeholder itself.
enum DisplayName {
    static var unknownAlbum: String { String(localized: "Unknown Album") }
    static var unknownArtist: String { String(localized: "Unknown Artist") }

    static func album(_ title: String?) -> String { title ?? unknownAlbum }
    static func artist(_ name: String?) -> String { name ?? unknownArtist }
}

/// Display order. Rust returns lists in code-point order; people expect the
/// locale's (case- and accent-insensitive, numbers by value). Unknown groups
/// go last. Only the display order lives here: grouping stays in Rust.
enum LibrarySort {
    /// `localizedStandardCompare`, with `nil` (unknown) after every name.
    static func compare(_ a: String?, _ b: String?) -> ComparisonResult {
        switch (a, b) {
        case (nil, nil): .orderedSame
        case (nil, _): .orderedDescending
        case (_, nil): .orderedAscending
        case let (a?, b?): a.localizedStandardCompare(b)
        }
    }

    /// Orders by each comparison in turn, then by `tiebreak` so equal names
    /// keep a stable order.
    private static func sorted<T>(
        _ items: [T], by keys: [(T) -> String?], tiebreak: (T) -> String
    ) -> [T] {
        items.sorted { x, y in
            for key in keys {
                let order = compare(key(x), key(y))
                if order != .orderedSame { return order == .orderedAscending }
            }
            return tiebreak(x) < tiebreak(y)
        }
    }

    static func albums(_ albums: [AlbumInfo]) -> [AlbumInfo] {
        sorted(albums, by: [\.title, \.artist], tiebreak: \.key)
    }

    static func artists(_ artists: [ArtistInfo]) -> [ArtistInfo] {
        sorted(artists, by: [\.name], tiebreak: \.key)
    }

    static func tracks(_ tracks: [TrackInfo]) -> [TrackInfo] {
        sorted(tracks, by: [\.title, \.artist, \.album], tiebreak: \.id)
    }

    /// An artist's albums for its page: its tracks split by album key, the
    /// albums by title, each album's tracks kept in the order Rust gave
    /// (disc, track number, title).
    static func albumSections(
        trackIds: [String], tracksById: [String: TrackInfo], albumsByKey: [String: AlbumInfo]
    ) -> [(album: AlbumInfo?, key: String, tracks: [TrackInfo])] {
        var order: [String] = []
        var byKey: [String: [TrackInfo]] = [:]
        for id in trackIds {
            guard let track = tracksById[id] else { continue }
            if byKey[track.albumKey] == nil { order.append(track.albumKey) }
            byKey[track.albumKey, default: []].append(track)
        }
        let sections = order.map { (album: albumsByKey[$0], key: $0, tracks: byKey[$0] ?? []) }
        return sections.sorted { a, b in
            let order = compare(a.album?.title, b.album?.title)
            return order == .orderedSame ? a.key < b.key : order == .orderedAscending
        }
    }
}
