import SpiralCore
import SwiftUI

// Plain download controls: standard menus, swipe actions and SF Symbols.

/// Which actions a set of tracks offers.
struct DownloadActions: Equatable {
    /// Some track isn't wanted yet: Download pins them.
    var download: Bool
    /// Some track is wanted or still on the phone: Remove Download excludes them.
    var remove: Bool

    init(_ group: GroupDownload) {
        download = group.wanted < group.tracks
        remove = group.wanted > 0 || group.held > 0
    }
}

/// A track row's one swipe action: Download while the track isn't wanted
/// (not downloaded, or still on the phone but being removed), Remove
/// Download while it is.
enum SwipeAction: Equatable {
    case download
    case remove

    init(_ status: DownloadStatus) {
        switch status {
        case .notDownloaded, .removing: self = .download
        case .downloaded, .queued, .outOfDate: self = .remove
        }
    }
}

/// Download and Remove Download for some tracks, as menu items.
struct DownloadMenuItems: View {
    let trackIds: [String]
    @Environment(DownloadsModel.self) private var downloads: DownloadsModel?

    var body: some View {
        if let downloads {
            let actions = DownloadActions(downloads.group(trackIds))
            if actions.download {
                Button("Download", systemImage: "arrow.down.circle") {
                    Task { await downloads.download(trackIds) }
                }
            }
            if actions.remove {
                Button("Remove Download", systemImage: "minus.circle", role: .destructive) {
                    Task { await downloads.removeDownload(trackIds) }
                }
            }
        }
    }
}

extension View {
    /// A track row's download actions: in its context menu, and as a swipe.
    func downloadActions(trackId: String) -> some View {
        modifier(TrackDownloadActions(trackId: trackId))
    }
}

private struct TrackDownloadActions: ViewModifier {
    let trackId: String
    @Environment(DownloadsModel.self) private var downloads: DownloadsModel?

    func body(content: Content) -> some View {
        content
            .contextMenu { DownloadMenuItems(trackIds: [trackId]) }
            .swipeActions(edge: .trailing, allowsFullSwipe: false) {
                if let downloads {
                    switch SwipeAction(downloads.status(trackId)) {
                    case .remove:
                        Button("Remove Download", systemImage: "minus.circle", role: .destructive) {
                            Task { await downloads.removeDownload([trackId]) }
                        }
                    case .download:
                        Button("Download", systemImage: "arrow.down.circle") {
                            Task { await downloads.download([trackId]) }
                        }
                        .tint(.accentColor)
                    }
                }
            }
    }
}

/// An album's or playlist's download menu, for its toolbar.
struct GroupDownloadMenu: View {
    let trackIds: [String]
    @Environment(DownloadsModel.self) private var downloads: DownloadsModel?

    var body: some View {
        if let downloads, !trackIds.isEmpty {
            let group = downloads.group(trackIds)
            Menu {
                Text(DownloadText.downloaded(group))
                DownloadMenuItems(trackIds: trackIds)
            } label: {
                Label("Downloads", systemImage: Self.symbol(group.coverage))
            }
            .accessibilityIdentifier("groupDownloads")
        }
    }

    static func symbol(_ coverage: GroupCoverage) -> String {
        switch coverage {
        case .all: "arrow.down.circle.fill"
        case .some: "arrow.down.circle.dotted"
        case .none: "arrow.down.circle"
        }
    }
}

/// A track's download state in its row. Nothing when it isn't downloaded.
struct DownloadStatusIcon: View {
    let trackId: String
    @Environment(DownloadsModel.self) private var downloads: DownloadsModel?

    var body: some View {
        if let downloads {
            let status = downloads.status(trackId)
            let progress = downloads.progress[trackId]
            Group {
                switch status {
                case .downloaded:
                    Image(systemName: "arrow.down.circle.fill")
                        .accessibilityLabel("Downloaded")
                case .queued, .outOfDate:
                    if let progress {
                        ProgressRing(fraction: progress.fraction)
                            .accessibilityLabel("Downloading")
                    } else if status == .queued {
                        Image(systemName: "clock")
                            .accessibilityLabel("Waiting to download")
                    } else {
                        Image(systemName: "arrow.triangle.2.circlepath")
                            .accessibilityLabel("Out of date")
                    }
                case .removing:
                    Image(systemName: "minus.circle")
                        .accessibilityLabel("Removing download")
                case .notDownloaded:
                    EmptyView()
                }
            }
            .font(.footnote)
            .foregroundStyle(.secondary)
        }
    }
}

/// A small ring filling as a download writes; spinning while its size is unknown.
private struct ProgressRing: View {
    let fraction: Double?

    var body: some View {
        if let fraction {
            ZStack {
                Circle().stroke(.quaternary, lineWidth: 2)
                Circle()
                    .trim(from: 0, to: fraction)
                    .stroke(.tint, style: StrokeStyle(lineWidth: 2, lineCap: .round))
                    .rotationEffect(.degrees(-90))
            }
            .frame(width: 13, height: 13)
            .accessibilityValue(Text(fraction, format: .percent.precision(.fractionLength(0))))
        } else {
            ProgressView().controlSize(.mini)
        }
    }
}

enum DownloadText {
    static func bytes(_ bytes: UInt64) -> String {
        Int64(clamping: bytes).formatted(.byteCount(style: .file))
    }

    static func downloaded(_ group: GroupDownload) -> String {
        String(localized: "\(Int(group.downloaded)) of \(Int(group.tracks)) songs downloaded")
    }
}

// MARK: Settings

/// The Computer tab's Downloads section: the auto-download switch with its
/// prompts, cellular, space used and the paused-for-space state.
struct DownloadsSection: View {
    @Bindable var downloads: DownloadsModel
    let library: LibraryModel
    @State private var confirmingOn = false
    @State private var confirmingOff = false

    var body: some View {
        Section {
            Toggle("Download Automatically", isOn: Binding(
                get: { downloads.auto },
                set: { on in
                    if on { confirmingOn = true } else { confirmingOff = true }
                }))
                .accessibilityIdentifier("autoDownload")
            Toggle("Download over Cellular", isOn: $downloads.overCellular)
                .accessibilityIdentifier("downloadOverCellular")
            LabeledContent("Space Used", value: String(
                localized: "\(DownloadText.bytes(downloads.usedBytes)) · \(downloads.heldCount) songs"))
            if downloads.waitingCount > 0 {
                LabeledContent("Waiting to Download", value: downloads.waitingCount.formatted())
            }
            if downloads.pausedForSpace {
                Label("Paused: not enough space", systemImage: "exclamationmark.triangle")
                    .foregroundStyle(.orange)
                    .accessibilityIdentifier("pausedForSpace")
            }
            if let error = downloads.editError {
                Label(error, systemImage: "exclamationmark.triangle")
                    .foregroundStyle(.orange)
            }
        } header: {
            Text("Downloads")
        } footer: {
            if downloads.pausedForSpace {
                Text("Downloads go on when more than 1 GB is free.")
            } else {
                Text("Automatic downloads keep the whole library on this phone, except songs you removed.")
            }
        }
        .sheet(isPresented: $confirmingOn) {
            SwitchOnSheet(downloads: downloads, library: library)
        }
        .alert("Turn Off Automatic Downloads?", isPresented: $confirmingOff) {
            Button("Keep Downloaded Files") {
                Task { await downloads.switchOff(keepDownloaded: true) }
            }
            .keyboardShortcut(.defaultAction)
            Button("Remove All", role: .destructive) {
                Task { await downloads.switchOff(keepDownloaded: false) }
            }
            Button("Cancel", role: .cancel) {}
        } message: {
            Text("Songs already on this phone can stay. New songs won't download.")
        }
    }
}

/// Confirms switching auto-download on: how many songs, their size, the
/// space free, and the songs removed earlier, which stay off unless
/// "Include them too" is checked.
private struct SwitchOnSheet: View {
    let downloads: DownloadsModel
    let library: LibraryModel
    @Environment(\.dismiss) private var dismiss
    @State private var preview: SwitchOnPreview?
    @State private var includeExcluded = false

    var body: some View {
        NavigationStack {
            Form {
                if let preview {
                    content(preview)
                } else {
                    ProgressView()
                }
            }
            .navigationTitle("Download Automatically")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Cancel") { dismiss() }
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button("Turn On") {
                        let include = includeExcluded
                        dismiss()
                        Task { await downloads.switchOn(includeExcluded: include) }
                    }
                    .disabled(preview == nil)
                    .accessibilityIdentifier("confirmAutoDownload")
                }
            }
        }
        .presentationDetents([.medium, .large])
        .task { preview = await downloads.switchOnPreview() }
    }

    @ViewBuilder private func content(_ preview: SwitchOnPreview) -> some View {
        let include = includeExcluded && !preview.excluded.isEmpty
        let count = preview.tracks + (include ? UInt64(preview.excluded.count) : 0)
        let bytes = preview.bytes + (include ? preview.excludedBytes : 0)
        let toDownload = preview.bytesToDownload + (include ? preview.excludedBytesToDownload : 0)
        Section {
            Text("Download \(Int(count)) songs (\(DownloadText.bytes(bytes))) to this phone?")
            if let free = downloads.freeBytes() {
                LabeledContent("Free on This Phone", value: DownloadText.bytes(free))
                if toDownload + DownloadEngine.reserveBytes > free {
                    Label("Not everything fits. Downloads pause when 1 GB is left.",
                          systemImage: "exclamationmark.triangle")
                        .foregroundStyle(.orange)
                }
            }
        }
        if !preview.excluded.isEmpty {
            Section {
                Text("\(preview.excluded.count) songs you removed earlier will stay off this phone.")
                ForEach(preview.excluded.prefix(Self.namesShown), id: \.self) { id in
                    Text(library.tracksById[id]?.title ?? id)
                        .foregroundStyle(.secondary)
                }
                if preview.excluded.count > Self.namesShown {
                    Text("And \(preview.excluded.count - Self.namesShown) more")
                        .foregroundStyle(.secondary)
                }
                Toggle("Include them too", isOn: $includeExcluded)
                    .accessibilityIdentifier("includeExcluded")
            }
        }
    }

    private static let namesShown = 5
}
