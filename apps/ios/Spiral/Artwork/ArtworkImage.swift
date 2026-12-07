import SwiftUI
import UIKit

/// An album cover by hash, loaded through the artwork store. Its task is tied
/// to the view, so a cell that scrolls away cancels its request.
struct ArtworkImage: View {
    let hash: String?
    let size: ArtworkSize
    @Environment(\.artworkStore) private var store
    @State private var image: UIImage?

    var body: some View {
        let key = hash.flatMap { ArtworkKey(hash: $0, size: size) }
        Color.clear
            .overlay {
                if let image = image ?? key.flatMap({ store?.cached($0) }) {
                    Image(uiImage: image).resizable().scaledToFill()
                } else {
                    ArtworkPlaceholder(systemImage: "music.note")
                }
            }
            .clipShape(RoundedRectangle(cornerRadius: size == .small ? 4 : 8))
            .task(id: key) {
                image = nil
                guard let key, let store else { return }
                image = await store.image(key)
            }
            .accessibilityHidden(true)
    }
}

struct ArtworkPlaceholder: View {
    let systemImage: String

    var body: some View {
        Rectangle()
            .fill(.quaternary)
            .overlay {
                Image(systemName: systemImage)
                    .font(.title2)
                    .foregroundStyle(.secondary)
            }
    }
}
