import SpiralCore
import SwiftUI

/// A playlist's cover, drawn as the desktop draws it:
/// - its own image (`cover`), if the host has one: a custom image now; a
///   design cover once the host saves designs as images too;
/// - else, in design mode, the design's gradient (with a plain note until the
///   host sends the design as an image: its icons are the desktop's own);
/// - else a mosaic of up to four album covers from its tracks.
struct PlaylistArt: View {
    let playlist: PlaylistInfo
    let library: LibraryModel
    let size: ArtworkSize

    var body: some View {
        Group {
            if let cover = playlist.cover {
                ArtworkImage(hash: cover, size: size, placeholder: "music.note.list", rounded: false)
            } else if playlist.imageMode == "design" {
                PlaylistDesignArt(start: playlist.coverBackground, end: playlist.coverBackgroundEnd)
            } else {
                PlaylistMosaic(
                    hashes: PlaylistCovers.mosaic(
                        trackIds: playlist.trackIds, tracksById: library.tracksById, artwork: library.artwork(for:)),
                    size: size == .large ? .medium : .small)
            }
        }
        .clipShape(RoundedRectangle(cornerRadius: size == .small ? 4 : 8))
        .accessibilityHidden(true)
    }
}

enum PlaylistCovers {
    /// The covers a generated playlist shows: in playlist order, one per album
    /// (tracks of one album share a tile), skipping tracks without art, at
    /// most `limit`.
    static func mosaic(
        trackIds: [String],
        tracksById: [String: TrackInfo],
        artwork: (TrackInfo) -> String?,
        limit: Int = 4
    ) -> [String] {
        var albums = Set<String>()
        var hashes: [String] = []
        for id in trackIds {
            guard hashes.count < limit, let track = tracksById[id], let hash = artwork(track) else { continue }
            if albums.insert(track.albumKey).inserted { hashes.append(hash) }
        }
        return hashes
    }

    /// The desktop's default design color.
    static let defaultBackground = Color(red: 0x4F / 255, green: 0x46 / 255, blue: 0xE5 / 255)

    /// A `#rgb` or `#rrggbb` color as the desktop stores it; `nil` otherwise.
    static func color(hex: String?) -> Color? {
        guard var text = hex?.trimmingCharacters(in: .whitespaces), text.hasPrefix("#") else { return nil }
        text.removeFirst()
        if text.count == 3 { text = text.map { "\($0)\($0)" }.joined() }
        guard text.count == 6, let value = UInt32(text, radix: 16) else { return nil }
        return Color(
            red: Double((value >> 16) & 0xFF) / 255,
            green: Double((value >> 8) & 0xFF) / 255,
            blue: Double(value & 0xFF) / 255)
    }
}

/// A design cover: the background color, or a gradient from it to the end
/// color at 135° (top left to bottom right), with a white icon.
struct PlaylistDesignArt: View {
    let start: String?
    let end: String?

    var body: some View {
        let first = PlaylistCovers.color(hex: start) ?? PlaylistCovers.defaultBackground
        let colors = PlaylistCovers.color(hex: end).map { [first, $0] } ?? [first, first]
        LinearGradient(colors: colors, startPoint: .topLeading, endPoint: .bottomTrailing)
            .overlay {
                GeometryReader { proxy in
                    Image(systemName: "music.note")
                        .resizable()
                        .scaledToFit()
                        .foregroundStyle(.white)
                        .shadow(color: .black.opacity(0.35), radius: 1, y: 1)
                        .frame(width: proxy.size.width * 0.42, height: proxy.size.height * 0.42)
                        .frame(maxWidth: .infinity, maxHeight: .infinity)
                }
            }
    }
}

/// One to four album covers: one fills it, two side by side, three with the
/// first down the left, four in a grid. None shows a placeholder.
struct PlaylistMosaic: View {
    let hashes: [String]
    let size: ArtworkSize
    @Environment(\.theme) private var theme

    var body: some View {
        switch hashes.count {
        case 0:
            ArtworkPlaceholder(systemImage: "square.stack")
        case 1:
            tile(0)
        case 2:
            HStack(spacing: 1) { tile(0); tile(1) }.background(theme.border)
        case 3:
            HStack(spacing: 1) {
                tile(0)
                VStack(spacing: 1) { tile(1); tile(2) }
            }
            .background(theme.border)
        default:
            VStack(spacing: 1) {
                HStack(spacing: 1) { tile(0); tile(1) }
                HStack(spacing: 1) { tile(2); tile(3) }
            }
            .background(theme.border)
        }
    }

    private func tile(_ index: Int) -> some View {
        ArtworkImage(hash: hashes[index], size: size, rounded: false)
    }
}
