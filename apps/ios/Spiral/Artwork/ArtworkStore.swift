import Foundation
import ImageIO
import UIKit

/// Image sizes asked of the host, by the longer side in pixels.
enum ArtworkSize: Int, Sendable, CaseIterable {
    /// List rows.
    case small = 120
    /// Small grid cells and headers.
    case medium = 300
    /// Album grid and album pages.
    case large = 600

    /// The size kept for every cover after a sync, so the library has art
    /// without the host. Other sizes are fetched as cells need them.
    static let offline = ArtworkSize.medium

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
    private(set) var size: ArtworkSize

    /// `nil` for anything but a plain hash (letters, digits, `-`, `_`), so a
    /// crafted value can't name another path on the host or in the cache.
    init?(hash: String, size: ArtworkSize) {
        guard (1...128).contains(hash.count),
              hash.allSatisfy({ $0.isASCII && ($0.isLetter || $0.isNumber || $0 == "-" || $0 == "_") })
        else { return nil }
        self.hash = hash
        self.size = size
    }

    /// The same cover at another size.
    func resized(to size: ArtworkSize) -> ArtworkKey {
        var key = self
        key.size = size
        return key
    }

    var fileName: String { "\(hash)-\(size.rawValue)" }
}

/// Album covers from the host, cached in memory and on disk. Disk files live
/// in Application Support, excluded from backup, not in Caches: the covers a
/// sync prefetches are what the library shows offline, so the system mustn't
/// purge them.
final class ArtworkStore: Sendable {
    private let transport: any ArtworkTransport
    private let folder: URL
    private let memory = ImageMemory()

    static let standardFolder = URL.applicationSupportDirectory.appending(path: "Artwork", directoryHint: .isDirectory)

    init(transport: any ArtworkTransport, folder: URL = ArtworkStore.standardFolder) {
        self.transport = transport
        self.folder = folder
        var url = folder
        try? FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
        var values = URLResourceValues()
        values.isExcludedFromBackup = true
        try? url.setResourceValues(values)
    }

    func file(for key: ArtworkKey) -> URL {
        folder.appending(path: key.fileName)
    }

    func isSaved(_ key: ArtworkKey) -> Bool {
        FileManager.default.fileExists(atPath: file(for: key).path(percentEncoded: false))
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
        } else if let larger = ArtworkSize.allCases.first(where: { $0.rawValue > key.size.rawValue && isSaved(key.resized(to: $0)) }) {
            // A larger copy is on disk (after a sync, the offline size always
            // is): shrink it here rather than ask the host for this size.
            guard let image = Self.downscaled(self.file(for: key.resized(to: larger)), to: key.size), !Task.isCancelled else {
                return nil
            }
            memory[key] = image
            return image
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

    /// The same cover at another size from memory or disk, larger first: shown
    /// while the asked size loads, and instead of it when the host can't be
    /// reached. Never asks the host.
    func nearest(_ key: ArtworkKey) async -> UIImage? {
        for size in ArtworkSize.allCases.reversed() where size != key.size {
            let other = key.resized(to: size)
            if let image = memory[other] { return image }
            if let data = try? Data(contentsOf: file(for: other)),
               let image = await UIImage(data: data)?.byPreparingForDisplay() {
                memory[other] = image
                return image
            }
        }
        return nil
    }

    /// Saves the offline size of each cover not yet on disk, `width` requests
    /// at a time, reporting (done, total) as it goes. Returns `true` once every
    /// cover is saved or the host has none for it; `false` if it stopped early
    /// (the host went away, asked to wait, or the task was cancelled), so the
    /// next sync resumes with what's still missing.
    func prefetch(
        _ hashes: some Sequence<String>,
        width: Int = 4,
        progress: @MainActor @Sendable (_ done: Int, _ total: Int) -> Void = { _, _ in }
    ) async -> Bool {
        var seen = Set<String>()
        let missing = hashes
            .filter { seen.insert($0).inserted }
            .compactMap { ArtworkKey(hash: $0, size: .offline) }
            .filter { !isSaved($0) }
        guard !missing.isEmpty else { return true }
        let total = missing.count
        await progress(0, total)
        return await withTaskGroup(of: TransportError?.self) { group in
            var next = 0
            var done = 0
            func start() {
                guard next < total else { return }
                let key = missing[next]
                next += 1
                group.addTask { await self.save(key) }
            }
            for _ in 0..<min(width, total) { start() }
            while let failure = await group.next() {
                switch failure {
                case nil, .status:
                    // Saved, or the host has no image for this hash: either
                    // way there's nothing more to fetch for it.
                    done += 1
                case .unreachable, .unauthorized, .busy, .cancelled:
                    group.cancelAll()
                    await progress(done, total)
                    return false
                }
                if done == total || done.isMultiple(of: 8) { await progress(done, total) }
                if Task.isCancelled {
                    group.cancelAll()
                    return false
                }
                start()
            }
            return done == total
        }
    }

    /// Fetches one image to disk without decoding it.
    private func save(_ key: ArtworkKey) async -> TransportError? {
        do {
            let data = try await transport.artwork(hash: key.hash, max: key.size.rawValue)
            try? data.write(to: file(for: key), options: .atomic)
            return nil
        } catch {
            return error
        }
    }

    /// The image in `file`, decoded at no more than `size` pixels on its longer
    /// side, without decoding it whole first.
    static func downscaled(_ file: URL, to size: ArtworkSize) -> UIImage? {
        guard let source = CGImageSourceCreateWithURL(file as CFURL, nil) else { return nil }
        let options: [CFString: Any] = [
            kCGImageSourceCreateThumbnailFromImageAlways: true,
            kCGImageSourceCreateThumbnailWithTransform: true,
            kCGImageSourceShouldCacheImmediately: true,
            kCGImageSourceThumbnailMaxPixelSize: size.rawValue,
        ]
        guard let image = CGImageSourceCreateThumbnailAtIndex(source, 0, options as CFDictionary) else { return nil }
        return UIImage(cgImage: image)
    }

    /// Deletes saved images whose hash the library no longer names, after a
    /// sync, so the folder doesn't keep covers of removed albums.
    func prune(keeping hashes: Set<String>) async {
        let names = (try? FileManager.default.contentsOfDirectory(atPath: folder.path(percentEncoded: false))) ?? []
        for name in names {
            // Files are "hash-size", and a hash may hold a "-" too, so split
            // at the last one.
            guard let dash = name.lastIndex(of: "-") else { continue }
            if !hashes.contains(String(name[..<dash])) {
                try? FileManager.default.removeItem(at: folder.appending(path: name))
            }
        }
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
        // Decoded bytes: a 600 px cover is about 1.4 MB, a 120 px one 57 KB.
        cache.totalCostLimit = 64 * 1024 * 1024
        return cache
    }()

    subscript(key: ArtworkKey) -> UIImage? {
        get { cache.object(forKey: key.fileName as NSString) }
        set {
            if let newValue {
                cache.setObject(newValue, forKey: key.fileName as NSString, cost: Self.cost(of: newValue))
            }
        }
    }

    /// The decoded size in bytes.
    static func cost(of image: UIImage) -> Int {
        if let cgImage = image.cgImage { return cgImage.bytesPerRow * cgImage.height }
        return Int(image.size.width * image.scale * image.size.height * image.scale * 4)
    }
}
