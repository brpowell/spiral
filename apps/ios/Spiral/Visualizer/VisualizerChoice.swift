import Foundation
import SpiralCore

/// The visualizer to draw: the host's, with its layers checked by Rust and its
/// scripts read from the cache, or the built-in bars.
struct VisualizerChoice: Equatable, Sendable {
    let itemId: String
    let name: String
    let fromHost: Bool
    /// The customization revision the host's came in; nil for the built-in.
    let revision: UInt64?
    let layers: [Layer]

    struct Layer: Equatable, Sendable {
        let kind: VizLayerKind
        let x, y, width, height: Double
        let opacity, scale, translateX, translateY, rotation: Double
        let blend: String?
        let loops: Bool
        /// Script layers: the entry module's text.
        let source: String?
        /// Media layers: the file, served to the page by hash.
        let media: VizMedia?
    }

    /// The most a script may be, as `MAX_RENDERER_SOURCE_BYTES` in
    /// `libs/viz-runtime` (the sandbox checks again).
    static let maxSourceBytes = 512 * 1024

    enum Refusal: Error, CustomStringConvertible {
        case unreadable(String)
        var description: String {
            switch self {
            case .unreadable(let why): why
            }
        }
    }

    /// The host's visualizer from a cached slot. Throws when Rust refuses its
    /// layers or a script can't be read; the caller shows the built-in one.
    init(slot: CachedSlot) throws {
        let layers = try visualizerLayers(slot: slot)
        itemId = slot.itemId
        name = slot.itemName
        fromHost = true
        revision = slot.revision
        self.layers = try layers.map { layer in
            switch layer.kind {
            case .canvas, .webgl:
                try Self.layer(layer, source: Self.readScript(layer.file), media: nil)
            case .image, .video:
                try Self.layer(layer, source: nil, media: VizMedia(layer.file))
            }
        }
    }

    /// Layers a test made: built in, or as if from the host when it gives a
    /// revision.
    init(testItemId: String, layers: [Layer], revision: UInt64? = nil) {
        self.init(itemId: testItemId, name: testItemId, layers: layers, revision: revision)
    }

    private init(itemId: String, name: String, layers: [Layer], revision: UInt64? = nil) {
        self.itemId = itemId
        self.name = name
        fromHost = revision != nil
        self.revision = revision
        self.layers = layers
    }

    /// The built-in bars, from the app's own copy of the desktop's built-in
    /// visualizer. No layers when the runtime bundle is missing (a build
    /// without `scripts/build-viz-runtime.sh`): nothing is drawn.
    static let builtIn: VisualizerChoice = {
        let source = VizRuntime.bundle
            .flatMap { try? String(contentsOf: $0.appending(path: "builtin-bars.js"), encoding: .utf8) }
        let layers = source.map { source in
            [
                Layer(
                    kind: .canvas, x: 0, y: 0, width: 1, height: 1, opacity: 1, scale: 1, translateX: 0,
                    translateY: 0, rotation: 0, blend: nil, loops: true, source: source, media: nil)
            ]
        }
        return VisualizerChoice(itemId: "spiral.visualizer.bars", name: "Bars", layers: layers ?? [])
    }()

    private static func layer(_ layer: VizLayer, source: String?, media: VizMedia?) throws -> Layer {
        Layer(
            kind: layer.kind, x: layer.x, y: layer.y, width: layer.width, height: layer.height,
            opacity: layer.opacity, scale: layer.scale, translateX: layer.translateX,
            translateY: layer.translateY, rotation: layer.rotation, blend: layer.blend, loops: layer.loops,
            source: source, media: media)
    }

    /// A script from the cache. Rust checked its hash when it arrived and its
    /// size since; this checks the size once more as it reads.
    private static func readScript(_ file: CachedFile) throws -> String {
        guard file.size <= maxSourceBytes else { throw Refusal.unreadable("\(file.path) is too large") }
        let url = URL(filePath: file.localPath)
        guard let data = try? Data(contentsOf: url), data.count == file.size,
            let text = String(data: data, encoding: .utf8)
        else { throw Refusal.unreadable("\(file.path) can't be read") }
        return text
    }
}

/// A media file a layer shows, served to the page as `media/<sha256>`.
struct VizMedia: Equatable, Sendable {
    let sha256: String
    let url: URL
    let mediaType: String
    let size: UInt64

    init(_ file: CachedFile) {
        sha256 = file.sha256
        url = URL(filePath: file.localPath)
        mediaType = file.mediaType
        size = file.size
    }
}
