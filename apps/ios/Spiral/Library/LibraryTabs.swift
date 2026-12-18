import SpiralCore
import SwiftUI

/// The library, one tab per list, plus the computer it comes from.
struct LibraryTabs: View {
    let session: LibrarySession
    @ObservedObject var pairing: PairingModel
    let welcome: WelcomeFlow
    @State private var showsNowPlaying = false

    var body: some View {
        TabView {
            Tab("Albums", systemImage: "square.stack") {
                LibraryStack(session: session) { AlbumsView(library: session.library) }
                    .miniPlayer(session: session) { showsNowPlaying = true }
            }
            Tab("Artists", systemImage: "music.mic") {
                LibraryStack(session: session) { ArtistsView(library: session.library) }
                    .miniPlayer(session: session) { showsNowPlaying = true }
            }
            Tab("Playlists", systemImage: "music.note.list") {
                LibraryStack(session: session) { PlaylistsView(library: session.library) }
                    .miniPlayer(session: session) { showsNowPlaying = true }
            }
            Tab("Songs", systemImage: "music.note") {
                LibraryStack(session: session) { SongsView(library: session.library) }
                    .miniPlayer(session: session) { showsNowPlaying = true }
            }
            Tab("Computer", systemImage: "desktopcomputer") {
                PairingView(model: pairing, session: session, welcome: welcome)
                    .miniPlayer(session: session) { showsNowPlaying = true }
            }
        }
        .environment(session.downloadsModel)
        .sheet(isPresented: $showsNowPlaying) {
            NowPlayingView(
                player: session.player, library: session.library, customization: session.customization,
                hostName: session.host.hostName)
                .environment(\.artworkStore, session.artwork)
                .environment(session.downloadsModel)
        }
    }
}

private extension View {
    /// The mini player above the tab bar, on each tab.
    func miniPlayer(session: LibrarySession, open: @escaping () -> Void) -> some View {
        safeAreaInset(edge: .bottom, spacing: 0) {
            MiniPlayer(player: session.player, library: session.library, open: open)
        }
    }
}

/// A tab's navigation stack: the sync status in the toolbar, pull to refresh,
/// and a placeholder until the first sync has filled the replica.
struct LibraryStack<Content: View>: View {
    let session: LibrarySession
    @ViewBuilder let content: () -> Content

    var body: some View {
        NavigationStack {
            Group {
                if session.library.hasLibrary {
                    content()
                } else {
                    FirstSyncView(session: session)
                }
            }
            .themedPage()
            .refreshable { await session.sync() }
            .toolbar {
                ToolbarItem(placement: .topBarTrailing) { SyncStatusMenu(session: session) }
            }
            .navigationDestination(for: AlbumRoute.self) { route in
                AlbumDetailView(library: session.library, albumKey: route.key).themedPage()
            }
            .navigationDestination(for: ArtistRoute.self) { route in
                ArtistDetailView(library: session.library, artistKey: route.key).themedPage()
            }
            .navigationDestination(for: PlaylistRoute.self) { route in
                PlaylistDetailView(library: session.library, playlistId: route.id).themedPage()
            }
        }
    }
}

struct AlbumRoute: Hashable { let key: String }
struct ArtistRoute: Hashable { let key: String }
struct PlaylistRoute: Hashable { let id: String }

/// Shown before the replica has a library.
struct FirstSyncView: View {
    let session: LibrarySession

    var body: some View {
        if let readError = session.library.readError {
            ContentUnavailableView {
                Label("Couldn't Read the Library", systemImage: "exclamationmark.triangle")
            } description: {
                Text(readError)
            } actions: {
                Button("Try Again") { session.library.reload(.all) }
            }
        } else {
            syncState
        }
    }

    @ViewBuilder private var syncState: some View {
        switch session.status {
        case .failed(let failure):
            ContentUnavailableView {
                Label("Couldn't Sync", systemImage: "exclamationmark.triangle")
            } description: {
                Text(SyncStatusText.failure(failure, host: session.host.hostName))
            } actions: {
                Button("Try Again") { Task { await session.sync() } }
            }
        default:
            ContentUnavailableView {
                Label("Syncing Your Library", systemImage: "arrow.triangle.2.circlepath")
            } description: {
                Text("Copying the library from \(session.host.hostName).")
            } actions: {
                ProgressView()
            }
        }
    }
}

enum SyncStatusText {
    /// `brief` for the toolbar menu, whose lines are short.
    static func failure(_ failure: SyncFailure, host: String, brief: Bool = false) -> String {
        switch failure {
        case .unreachable where brief:
            String(localized: "Can't reach \(host)")
        case .unreachable(let reason):
            String(localized: "Can't reach \(host). \(reason)")
        case .busy:
            String(localized: "\(host) is busy. Trying again shortly.")
        case .removed:
            String(localized: "\(host) no longer accepts this phone.")
        case .other(let message):
            String(localized: "Sync failed: \(message)")
        }
    }

    static func lastSynced(_ date: Date?) -> String {
        guard let date else { return String(localized: "Not synced yet") }
        return String(localized: "Synced \(date.formatted(.relative(presentation: .named)))")
    }

    static func artwork(_ progress: ArtworkProgress) -> String {
        String(localized: "Downloading artwork (\(progress.done.formatted()) of \(progress.total.formatted()))")
    }
}

/// The toolbar's sync state: a spinner while syncing, a warning after a
/// failure, else a quiet icon. Its menu says when it last synced and syncs now.
struct SyncStatusMenu: View {
    let session: LibrarySession
    @Environment(\.theme) private var theme

    var body: some View {
        Menu {
            switch session.status {
            case .failed(let failure):
                Text(SyncStatusText.failure(failure, host: session.host.hostName, brief: true))
            case .syncing:
                Text("Syncing…")
            case .idle:
                EmptyView()
            }
            if let readError = session.library.readError {
                Text(readError)
            }
            Text(SyncStatusText.lastSynced(session.lastSynced))
            if let progress = session.artworkProgress {
                Text(SyncStatusText.artwork(progress))
            }
            Button("Sync Now", systemImage: "arrow.clockwise") { Task { await session.sync() } }
                .disabled(session.status == .syncing)
        } label: {
            switch session.status {
            case .syncing:
                ProgressView().accessibilityLabel("Syncing")
            case .failed:
                Image(systemName: "exclamationmark.arrow.triangle.2.circlepath")
                    .foregroundStyle(theme.warning)
                    .accessibilityLabel("Sync failed")
            case .idle where session.library.readError != nil:
                Image(systemName: "exclamationmark.triangle")
                    .foregroundStyle(theme.warning)
                    .accessibilityLabel("Couldn't read the library")
            case .idle:
                Image(systemName: "arrow.triangle.2.circlepath")
                    .foregroundStyle(theme.textSecondary)
                    .accessibilityLabel("Synced")
            }
        }
        .accessibilityIdentifier("syncStatus")
    }
}

/// The Computer tab's library summary.
struct LibraryStatusSection: View {
    let session: LibrarySession
    @Environment(\.theme) private var theme

    var body: some View {
        Section {
            LabeledContent("Songs", value: session.library.songs.count.formatted())
            LabeledContent("Albums", value: session.library.albums.count.formatted())
            if let readError = session.library.readError {
                Label(readError, systemImage: "exclamationmark.triangle")
                    .foregroundStyle(theme.warning)
            }
            switch session.status {
            case .syncing:
                HStack { ProgressView(); Text("Syncing…") }
            case .failed(let failure):
                Label(SyncStatusText.failure(failure, host: session.host.hostName),
                      systemImage: "exclamationmark.triangle")
                    .foregroundStyle(theme.warning)
            case .idle:
                TimelineView(.periodic(from: .now, by: 30)) { _ in
                    Text(SyncStatusText.lastSynced(session.lastSynced))
                }
            }
            if let progress = session.artworkProgress {
                ProgressView(value: Double(progress.done), total: Double(max(progress.total, 1))) {
                    Text(SyncStatusText.artwork(progress))
                }
            }
            Button("Sync Now") { Task { await session.sync() } }
                .disabled(session.status == .syncing)
        } header: {
            RowsHeader("Library")
        }
    }
}
