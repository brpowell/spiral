import SpiralCore
import SwiftUI

// MARK: Albums

struct AlbumsView: View {
    let library: LibraryModel
    private let columns = [GridItem(.adaptive(minimum: 150), spacing: 16)]

    var body: some View {
        ScrollView {
            LazyVGrid(columns: columns, alignment: .leading, spacing: 20) {
                ForEach(library.albums, id: \.key) { album in
                    NavigationLink(value: AlbumRoute(key: album.key)) {
                        AlbumCell(album: album)
                    }
                    .buttonStyle(.plain)
                    .contextMenu { DownloadMenuItems(trackIds: album.trackIds) }
                }
            }
            .padding()
        }
        .navigationTitle("Albums")
    }
}

struct AlbumCell: View {
    let album: AlbumInfo
    @Environment(\.theme) private var theme

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            ArtworkImage(hash: album.frontArtwork, size: .large)
                .aspectRatio(1, contentMode: .fit)
            Text(DisplayName.album(album.title))
                .themeFont(.subheadline)
                .foregroundStyle(theme.text)
                .lineLimit(1)
            Text(DisplayName.artist(album.artist))
                .themeFont(.subheadline)
                .foregroundStyle(theme.textSecondary)
                .lineLimit(1)
        }
        .accessibilityElement(children: .combine)
    }
}

struct AlbumDetailView: View {
    let library: LibraryModel
    let albumKey: String
    @Environment(\.play) private var play
    @Environment(\.theme) private var theme

    var body: some View {
        let album = library.albumsByKey[albumKey]
        let tracks = library.tracks(album?.trackIds ?? [])
        List {
            if let album {
                Section {
                    VStack(spacing: 8) {
                        ArtworkImage(hash: album.frontArtwork, size: .large)
                            .frame(width: 240, height: 240)
                        Text(DisplayName.album(album.title)).themeFont(.title3, weight: 600)
                        Text(DisplayName.artist(album.artist)).foregroundStyle(theme.textSecondary)
                        if let year = album.year {
                            Text(String(year)).themeFont(.footnote).foregroundStyle(theme.textSecondary)
                        }
                    }
                    .frame(maxWidth: .infinity)
                    .multilineTextAlignment(.center)
                    .listRowBackground(Color.clear)
                }
            }
            Section {
                PlayAllButtons(tracks: tracks)
                ForEach(Array(tracks.enumerated()), id: \.element.id) { index, track in
                    Button { play(tracks, startingAt: index) } label: {
                        TrackRow(track: track, style: .number)
                    }
                    .tint(theme.text)
                    .downloadActions(trackId: track.id)
                }
            }
            .themedRows()
        }
        .navigationTitle(DisplayName.album(album?.title))
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItem(placement: .topBarTrailing) { GroupDownloadMenu(trackIds: album?.trackIds ?? []) }
        }
    }
}

// MARK: Artists

struct ArtistsView: View {
    @Bindable var library: LibraryModel
    @Environment(\.theme) private var theme

    var body: some View {
        List {
            Section {
                ForEach(library.artists, id: \.key) { artist in
                    NavigationLink(value: ArtistRoute(key: artist.key)) {
                        HStack(spacing: 12) {
                            ArtistPortrait(hash: artist.portrait, size: .small)
                                .frame(width: 44, height: 44)
                            VStack(alignment: .leading) {
                                Text(DisplayName.artist(artist.name))
                                Text("\(artist.trackIds.count) songs")
                                    .themeFont(.footnote)
                                    .foregroundStyle(theme.textSecondary)
                            }
                        }
                    }
                }
            } header: {
                Picker("Artists", selection: $library.artistMode) {
                    Text("Discography").tag(ArtistMode.discography)
                    Text("Performers").tag(ArtistMode.performers)
                }
                .pickerStyle(.segmented)
                .textCase(nil)
                .padding(.vertical, 4)
            }
            .themedRows(.page)
        }
        .listStyle(.plain)
        .navigationTitle("Artists")
    }
}

/// An artist's portrait in a circle, or a placeholder if none is set.
struct ArtistPortrait: View {
    let hash: String?
    let size: ArtworkSize

    var body: some View {
        ArtworkImage(hash: hash, size: size, placeholder: "music.mic")
            .clipShape(Circle())
    }
}

/// An artist by key, looked up in the current list so it follows syncs. One
/// that a sync took away (or that the other mode lacks) shows as gone.
struct ArtistDetailView: View {
    let library: LibraryModel
    let artistKey: String

    var body: some View {
        if let artist = library.artists.first(where: { $0.key == artistKey }) {
            ArtistPage(library: library, artist: artist)
        } else {
            ContentUnavailableView(
                "Artist Not Found", systemImage: "music.mic",
                description: Text("This artist is no longer in the library."))
        }
    }
}

private struct ArtistPage: View {
    let library: LibraryModel
    let artist: ArtistInfo
    @Environment(\.play) private var play
    @Environment(\.theme) private var theme

    var body: some View {
        let sections = LibrarySort.albumSections(
            trackIds: artist.trackIds, tracksById: library.tracksById, albumsByKey: library.albumsByKey)
        let queue = sections.flatMap(\.tracks)
        List {
            if artist.portrait != nil {
                ArtistPortrait(hash: artist.portrait, size: .large)
                    .frame(width: 180, height: 180)
                    .frame(maxWidth: .infinity)
                    .listRowSeparator(.hidden)
            }
            PlayAllButtons(tracks: queue).themedRows()
            ForEach(sections, id: \.key) { section in
                Section {
                    ForEach(section.tracks, id: \.id) { track in
                        Button {
                            play(queue, startingAt: queue.firstIndex { $0.id == track.id } ?? 0)
                        } label: {
                            TrackRow(track: track, style: .number)
                        }
                        .tint(theme.text)
                        .downloadActions(trackId: track.id)
                    }
                } header: {
                    NavigationLink(value: AlbumRoute(key: section.key)) {
                        HStack(spacing: 12) {
                            ArtworkImage(hash: section.album?.frontArtwork, size: .small)
                                .frame(width: 44, height: 44)
                            VStack(alignment: .leading) {
                                Text(DisplayName.album(section.album?.title))
                                    .themeFont(.headline, weight: 500)
                                    .foregroundStyle(theme.text)
                                if let year = section.album?.year {
                                    Text(String(year))
                                        .themeFont(.caption1)
                                        .foregroundStyle(theme.textSecondary)
                                }
                            }
                        }
                    }
                    .textCase(nil)
                }
                .themedRows()
            }
        }
        .navigationTitle(DisplayName.artist(artist.name))
    }
}

// MARK: Playlists

struct PlaylistsView: View {
    let library: LibraryModel
    @Environment(\.theme) private var theme

    var body: some View {
        List(library.playlists, id: \.id) { playlist in
            NavigationLink(value: PlaylistRoute(id: playlist.id)) {
                HStack(spacing: 12) {
                    PlaylistArt(playlist: playlist, library: library, size: .small)
                        .frame(width: 44, height: 44)
                    VStack(alignment: .leading) {
                        Text(playlist.title)
                        Text("\(playlist.trackIds.count) songs")
                            .themeFont(.footnote)
                            .foregroundStyle(theme.textSecondary)
                    }
                }
            }
            .contextMenu { DownloadMenuItems(trackIds: playlist.trackIds) }
            .themedRows(.page)
        }
        .listStyle(.plain)
        .overlay {
            if library.playlists.isEmpty {
                ContentUnavailableView("No Playlists", systemImage: "music.note.list")
            }
        }
        .navigationTitle("Playlists")
    }
}

struct PlaylistDetailView: View {
    let library: LibraryModel
    let playlistId: String
    @Environment(\.play) private var play
    @Environment(\.theme) private var theme

    var body: some View {
        let playlist = library.playlists.first { $0.id == playlistId }
        let tracks = library.tracks(playlist?.trackIds ?? [])
        List {
            if let playlist {
                Section {
                    VStack(spacing: 8) {
                        PlaylistArt(playlist: playlist, library: library, size: .large)
                            .frame(width: 240, height: 240)
                        if let description = playlist.description, !description.isEmpty {
                            Text(description).foregroundStyle(theme.textSecondary)
                        }
                    }
                    .frame(maxWidth: .infinity)
                    .multilineTextAlignment(.center)
                    .listRowBackground(Color.clear)
                    .listRowSeparator(.hidden)
                }
            }
            PlayAllButtons(tracks: tracks).themedRows(.page)
            ForEach(Array(tracks.enumerated()), id: \.offset) { index, track in
                Button { play(tracks, startingAt: index) } label: {
                    TrackRow(track: track, style: .artwork(library.artwork(for: track)))
                }
                .tint(theme.text)
                .downloadActions(trackId: track.id)
            }
            .themedRows(.page)
        }
        .listStyle(.plain)
        .navigationTitle(playlist?.title ?? "")
        .toolbar {
            ToolbarItem(placement: .topBarTrailing) { GroupDownloadMenu(trackIds: playlist?.trackIds ?? []) }
        }
    }
}

// MARK: Songs

struct SongsView: View {
    let library: LibraryModel
    @Environment(\.play) private var play
    @Environment(\.theme) private var theme

    var body: some View {
        List {
            PlayAllButtons(tracks: library.songs).themedRows(.page)
            ForEach(Array(library.songs.enumerated()), id: \.element.id) { index, track in
                Button { play(library.songs, startingAt: index) } label: {
                    TrackRow(track: track, style: .artwork(library.artwork(for: track)))
                }
                .tint(theme.text)
                .downloadActions(trackId: track.id)
            }
            .themedRows(.page)
        }
        .listStyle(.plain)
        .navigationTitle("Songs")
    }
}

// MARK: Rows

struct TrackRow: View {
    enum Style { case number, artwork(String?) }

    let track: TrackInfo
    let style: Style
    @Environment(\.theme) private var theme

    var body: some View {
        HStack(spacing: 12) {
            switch style {
            case .number:
                Text(track.trackNumber.map(String.init) ?? "")
                    .themeFont(.subheadline)
                    .monospacedDigit()
                    .foregroundStyle(theme.textSecondary)
                    .frame(minWidth: 24, alignment: .trailing)
            case .artwork(let hash):
                ArtworkImage(hash: hash, size: .small)
                    .frame(width: 44, height: 44)
            }
            VStack(alignment: .leading, spacing: 2) {
                Text(track.title).lineLimit(1)
                if case .artwork = style {
                    Text("\(DisplayName.artist(track.artist)) · \(DisplayName.album(track.album))")
                        .themeFont(.footnote)
                        .foregroundStyle(theme.textSecondary)
                        .lineLimit(1)
                }
            }
            Spacer(minLength: 0)
            DownloadStatusIcon(trackId: track.id)
            if let seconds = track.durationSeconds {
                Text(Duration.seconds(seconds).formatted(.time(pattern: .minuteSecond)))
                    .themeFont(.footnote)
                    .monospacedDigit()
                    .foregroundStyle(theme.textSecondary)
            }
        }
        .foregroundStyle(theme.text)
        .contentShape(Rectangle())
    }
}
