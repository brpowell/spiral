import SwiftUI
import UIKit

/// A cover or portrait by hash, loaded through the artwork store. Its task is tied
/// to the view, so a cell that scrolls away cancels its request.
struct ArtworkImage: View {
    let hash: String?
    let size: ArtworkSize
    var placeholder = "music.note"
    /// Off when the caller clips it, such as a mosaic tile.
    var rounded = true
    @Environment(\.artworkStore) private var store
    @State private var image: UIImage?

    var body: some View {
        let key = hash.flatMap { ArtworkKey(hash: $0, size: size) }
        Color.clear
            .overlay {
                if let image = image ?? key.flatMap({ store?.cached($0) }) {
                    Image(uiImage: image).resizable().scaledToFill()
                } else {
                    ArtworkPlaceholder(systemImage: placeholder)
                }
            }
            .clipShape(RoundedRectangle(cornerRadius: rounded ? (size == .small ? 4 : 8) : 0))
            .task(id: key) {
                image = nil
                guard let key, let store else { return }
                // Show another saved size first (after a sync every cover has
                // the offline size), then the asked size once it's here. If
                // the host can't be reached, the saved size stays.
                if store.cached(key) == nil, !store.isSaved(key) {
                    image = await store.nearest(key)
                }
                if let exact = await store.image(key) { image = exact }
            }
            .accessibilityHidden(true)
    }
}

struct ArtworkPlaceholder: View {
    let systemImage: String
    @Environment(\.theme) private var theme

    var body: some View {
        Rectangle()
            .fill(theme.surfaceRaised)
            .overlay {
                Image(systemName: systemImage)
                    .font(.title2)
                    .foregroundStyle(theme.textMuted)
            }
    }
}
