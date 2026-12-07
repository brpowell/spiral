import Foundation
import UIKit

/// Image sizes asked of the host, by the longer side in pixels.
enum ArtworkSize: Int, Sendable, CaseIterable {
    /// List rows.
    case small = 120
    /// Small grid cells and headers.
    case medium = 300
    /// Album grid and album pages.
    case large = 600

    /// The size whose pixels cover `points` on a screen with this `scale`.
    static func covering(points: CGFloat, scale: CGFloat) -> ArtworkSize {
        let pixels = Int((points * scale).rounded(.up))
        return allCases.first { $0.rawValue >= pixels } ?? .large
    }
}

/// One image at one size. Artwork is content-addressed, so a key's bytes never
/// change and a cached file is never stale.
struct ArtworkKey: Hashable, Sendable {
    let hash: String
    let size: ArtworkSize

    /// `nil` for anything but a plain hash (letters, digits, `-`, `_`), so a
    /// crafted value can't name another path on the host or in the cache.
    init?(hash: String, size: ArtworkSize) {
        guard (1...128).contains(hash.count),
              hash.allSatisfy({ $0.isASCII && ($0.isLetter || $0.isNumber || $0 == "-" || $0 == "_") })
        else { return nil }
        self.hash = hash
        self.size = size
    }

    var fileName: String { "\(hash)-\(size.rawValue)" }
}

/// Album covers from the host, cached in memory and on disk. Disk files live
/// in Caches (the system may purge them; they're fetched again).
final class ArtworkStore: Sendable {
    private let transport: any ArtworkTransport
    private let folder: URL
    private let memory = ImageMemory()

    static let standardFolder = URL.cachesDirectory.appending(path: "Artwork", directoryHint: .isDirectory)

    init(transport: any ArtworkTransport, folder: URL = ArtworkStore.standardFolder) {
        self.transport = transport
        self.folder = folder
        try? FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
    }

    func file(for key: ArtworkKey) -> URL {
        folder.appending(path: key.fileName)
    }

    /// The image if it's in memory: no waiting, for a cell's first frame.
    func cached(_ key: ArtworkKey) -> UIImage? {
        memory[key]
    }

    /// The image from memory, disk or the host. `nil` if the host has none or
    /// can't be reached, or the task was cancelled (the cell scrolled away:
    /// cancelling the task cancels the request).
    func image(_ key: ArtworkKey) async -> UIImage? {
        if let image = memory[key] { return image }
        let file = file(for: key)
        let data: Data
        if let saved = try? Data(contentsOf: file) {
            data = saved
        } else {
            guard let fetched = try? await transport.artwork(hash: key.hash, max: key.size.rawValue) else {
                return nil
            }
            try? fetched.write(to: file, options: .atomic)
            data = fetched
        }
        guard !Task.isCancelled, let image = await UIImage(data: data)?.byPreparingForDisplay() else { return nil }
        memory[key] = image
        return image
    }

    /// Deletes every cached image: the user forgot the host.
    static func deleteAll(folder: URL = standardFolder) {
        try? FileManager.default.removeItem(at: folder)
    }
}

/// `NSCache` is thread-safe (documented), but isn't marked `Sendable`.
private final class ImageMemory: @unchecked Sendable {
    private let cache: NSCache<NSString, UIImage> = {
        let cache = NSCache<NSString, UIImage>()
        cache.countLimit = 400
        return cache
    }()

    subscript(key: ArtworkKey) -> UIImage? {
        get { cache.object(forKey: key.fileName as NSString) }
        set {
            if let newValue { cache.setObject(newValue, forKey: key.fileName as NSString) }
        }
    }
}
