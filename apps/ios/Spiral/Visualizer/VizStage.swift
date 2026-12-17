import Foundation
import OSLog
import WebKit

/// Where the visualizer runtime lives in the app: `VizRuntime.bundle`, built
/// by `scripts/build-viz-runtime.sh` from `libs/viz-runtime`.
enum VizRuntime {
    static let bundle = Bundle.main.url(forResource: "VizRuntime", withExtension: "bundle")
}

/// What the runtime says about a layer. Parsed from an untrusted message.
enum VizStatus: Equatable, Sendable {
    /// The layer drew its first frame.
    case drawing(layer: Int)
    /// The layer's sandbox failed and is starting again.
    case restarting(layer: Int, reason: String)
    /// The layer kept failing and stopped for good.
    case failed(layer: Int, reason: String)
    /// The web content process died (out of memory, a crash). Every layer is gone.
    case processTerminated
}

/// A locked-down WKWebView running `libs/viz-runtime`, and the only bridge to
/// it.
///
/// - Loads come only from `VizSchemeHandler`'s fixed files; a content rule
///   list blocks every other URL, the runtime's own `blob:` excepted.
/// - The page runs one script, the runtime, from the bundle. Pack code runs in
///   the runtime's worker, under the worker CSP and the runtime's lockdown,
///   and can reach neither the page nor the message handler.
/// - The runtime runs in the page's world, not an isolated `WKContentWorld`:
///   WebKit drops a worker's CSP header when an isolated world starts it
///   (`VizStageTests.testAWorkerFromAnIsolatedWorldLosesItsCsp`).
/// - Data goes in only through `callAsyncJavaScript`. What comes back on the
///   one message handler is parsed by `VizStage.status(from:)` and treated as
///   hostile.
/// - No navigation after the first load, no windows, no link previews, no
///   persistent storage, no camera or microphone.
@MainActor
final class VizStage: NSObject {
    /// Where the runtime runs. See above for why it isn't an isolated world.
    static let world = WKContentWorld.page
    static let handlerName = "vizStatus"
    /// Longest reason kept from the runtime. Its own cap is 512 characters.
    static let maxReasonLength = 600

    let webView: WKWebView
    let schemes: VizSchemeHandler
    var onStatus: ((VizStatus) -> Void)?

    /// Whether the page has loaded, for tests.
    private(set) var loaded = false
    private var navigated = false
    private var pendingScene: [String: Any]?
    private var frameInFlight = false
    /// Messages that weren't a status, for tests.
    private(set) var dropped = 0
    /// Navigations and windows refused after the first load, for tests.
    private(set) var refusedNavigations = 0

    /// Rules for every load the page makes: block all, then allow this
    /// app's origin and the blob URLs it mints. WebKit checks a worker's
    /// `import()` of the runtime's blob against these too; a blob URL ends in
    /// a random UUID, so the origin is as narrow as the rule can be, and only
    /// script already running in that origin can mint one.
    static let rules = """
        [
          {"trigger": {"url-filter": ".*"}, "action": {"type": "block"}},
          {"trigger": {"url-filter": "^spiral-viz://app/"}, "action": {"type": "ignore-previous-rules"}},
          {"trigger": {"url-filter": "^blob:spiral-viz://app/"}, "action": {"type": "ignore-previous-rules"}}
        ]
        """

    /// The compiled rules. Nil means they didn't compile: then nothing loads.
    static func ruleList() async -> WKContentRuleList? {
        try? await WKContentRuleListStore.default().compileContentRuleList(
            forIdentifier: "spiral-visualizer-v1", encodedContentRuleList: rules)
    }

    /// Nil when this build has no runtime bundle, or the rule list won't compile.
    static func make(testFiles: [String: VizSchemeHandler.Entry] = [:]) async -> VizStage? {
        guard let schemes = VizSchemeHandler(bundle: VizRuntime.bundle, testFiles: testFiles),
            let rules = await ruleList()
        else {
            log.error("visualizer runtime unavailable")
            return nil
        }
        return VizStage(schemes: schemes, rules: rules)
    }

    private init(schemes: VizSchemeHandler, rules: WKContentRuleList) {
        self.schemes = schemes
        let config = WKWebViewConfiguration()
        config.websiteDataStore = .nonPersistent()
        config.setURLSchemeHandler(schemes, forURLScheme: VizSchemeHandler.scheme)
        config.userContentController.add(rules)
        config.preferences.javaScriptCanOpenWindowsAutomatically = false
        config.preferences.isElementFullscreenEnabled = false
        config.preferences.isTextInteractionEnabled = false
        config.dataDetectorTypes = []
        config.allowsInlineMediaPlayback = true
        config.allowsAirPlayForMediaPlayback = false
        config.allowsPictureInPictureMediaPlayback = false
        // Layers' videos are muted; nothing may play sound.
        config.mediaTypesRequiringUserActionForPlayback = .audio
        config.suppressesIncrementalRendering = false
        webView = WKWebView(frame: .zero, configuration: config)
        super.init()
        config.userContentController.add(MessageRelay(self), contentWorld: Self.world, name: Self.handlerName)
        webView.navigationDelegate = self
        webView.uiDelegate = self
        webView.allowsLinkPreview = false
        webView.allowsBackForwardNavigationGestures = false
        webView.isOpaque = false
        webView.backgroundColor = .clear
        webView.scrollView.backgroundColor = .clear
        webView.scrollView.isScrollEnabled = false
        webView.scrollView.contentInsetAdjustmentBehavior = .never
        webView.isUserInteractionEnabled = false
        #if DEBUG
            webView.isInspectable = true
        #endif
        load()
    }

    private func load() {
        navigated = true
        webView.load(URLRequest(url: VizSchemeHandler.pageURL))
    }

    /// Loads the page again after its process died. The scene shown next
    /// waits for it.
    func reload() {
        guard !loaded else { return }
        navigated = false
        load()
    }

    /// Shows `choice`, replacing what was there. Its media is served by hash
    /// while it is on show.
    func show(_ choice: VisualizerChoice, theme: Theme, track: VizTrack, reducedMotion: Bool) {
        schemes.media = Dictionary(
            choice.layers.compactMap { $0.media }.map { ($0.sha256, $0) }, uniquingKeysWith: { first, _ in first })
        let scene: [String: Any] = [
            "visualizerId": choice.itemId,
            "layers": choice.layers.map(Self.layerJSON),
            "theme": ["name": theme.name, "tokens": theme.vizTokens],
            "reducedMotion": reducedMotion,
            "track": track.json,
        ]
        guard loaded else {
            pendingScene = scene
            return
        }
        call("spiralViz.start(scene)", ["scene": scene])
    }

    /// A new track for the scene on show. Its layers keep running.
    func update(track: VizTrack) {
        guard loaded else {
            pendingScene?["track"] = track.json
            return
        }
        call("spiralViz.track(track)", ["track": track.json])
    }

    /// One frame: the analyser bytes for now, or nil for silence. Skipped while
    /// the last one is still on its way.
    func push(frame: Data?, playing: Bool) {
        guard loaded, !frameInFlight else { return }
        frameInFlight = true
        let bytes: Any = frame.map { Array($0) } ?? NSNull()
        webView.callAsyncJavaScript(
            "spiralViz.frame(bytes, playing)", arguments: ["bytes": bytes, "playing": playing], in: nil,
            in: Self.world
        ) { [weak self] _ in
            self?.frameInFlight = false
        }
    }

    func resized() {
        guard loaded else { return }
        call("spiralViz.resize()", [:])
    }

    func stop() {
        schemes.media = [:]
        guard loaded else { return }
        call("spiralViz.stop()", [:])
    }

    /// Runs `script` where the runtime runs.
    func call(_ script: String, _ arguments: [String: Any]) {
        webView.callAsyncJavaScript(script, arguments: arguments, in: nil, in: Self.world) { result in
            if case .failure(let error) = result {
                Self.log.error("visualizer call: \(String(describing: error), privacy: .public)")
            }
        }
    }

    private static func layerJSON(_ layer: VisualizerChoice.Layer) -> [String: Any] {
        let kind =
            switch layer.kind {
            case .canvas: "canvas"
            case .webgl: "webgl"
            case .image: "image"
            case .video: "video"
            }
        var json: [String: Any] = [
            "kind": kind,
            "x": layer.x, "y": layer.y, "width": layer.width, "height": layer.height,
            "opacity": layer.opacity, "scale": layer.scale, "translateX": layer.translateX,
            "translateY": layer.translateY, "rotation": layer.rotation, "loops": layer.loops,
            "blend": layer.blend ?? NSNull(),
        ]
        if let source = layer.source { json["source"] = source }
        if let media = layer.media { json["sha256"] = media.sha256 }
        return json
    }

    /// A status from the runtime, or nil for anything else. Everything the
    /// message says is checked: its type, its layer, its reason's length.
    static func status(from body: Any) -> VizStatus? {
        guard let body = body as? [String: Any], body.count <= 3,
            let type = body["type"] as? String,
            let layer = body["layer"] as? Int, (0..<8).contains(layer)
        else { return nil }
        let reason = (body["reason"] as? String).map { String($0.prefix(maxReasonLength)) }
        switch (type, reason) {
        case ("drawing", nil): return .drawing(layer: layer)
        case ("restarting", let reason?): return .restarting(layer: layer, reason: reason)
        case ("failed", let reason?): return .failed(layer: layer, reason: reason)
        default: return nil
        }
    }

    fileprivate func received(_ message: WKScriptMessage) {
        guard message.world == Self.world, message.frameInfo.isMainFrame,
            let status = Self.status(from: message.body)
        else {
            dropped += 1
            return
        }
        onStatus?(status)
    }

    fileprivate static let log = Logger(subsystem: "com.spiralpowered.music", category: "visualizer")
}

extension VizStage: WKNavigationDelegate {
    func webView(
        _ webView: WKWebView, decidePolicyFor action: WKNavigationAction, preferences: WKWebpagePreferences
    ) async -> (WKNavigationActionPolicy, WKWebpagePreferences) {
        // The one load this view makes, from `init`. Nothing after it: no
        // links, no reloads, no frames, no other scheme.
        let first = navigated && !loaded && action.targetFrame?.isMainFrame == true
            && action.request.url == VizSchemeHandler.pageURL && action.navigationType == .other
        preferences.allowsContentJavaScript = true
        if !first { refusedNavigations += 1 }
        return (first ? .allow : .cancel, preferences)
    }

    func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
        guard !loaded else { return }
        loaded = true
        if let scene = pendingScene {
            pendingScene = nil
            call("spiralViz.start(scene)", ["scene": scene])
        }
    }

    func webViewWebContentProcessDidTerminate(_ webView: WKWebView) {
        Self.log.error("visualizer web process terminated")
        loaded = false
        frameInFlight = false
        onStatus?(.processTerminated)
    }
}

extension VizStage: WKUIDelegate {
    func webView(
        _ webView: WKWebView, createWebViewWith configuration: WKWebViewConfiguration,
        for action: WKNavigationAction, windowFeatures: WKWindowFeatures
    ) -> WKWebView? {
        refusedNavigations += 1
        return nil
    }

    func webView(
        _ webView: WKWebView, requestMediaCapturePermissionFor origin: WKSecurityOrigin,
        initiatedByFrame frame: WKFrameInfo, type: WKMediaCaptureType
    ) async -> WKPermissionDecision {
        .deny
    }

    func webView(
        _ webView: WKWebView, runJavaScriptAlertPanelWithMessage message: String,
        initiatedByFrame frame: WKFrameInfo
    ) async {}

    func webView(
        _ webView: WKWebView, runJavaScriptConfirmPanelWithMessage message: String,
        initiatedByFrame frame: WKFrameInfo
    ) async -> Bool {
        false
    }

    func webView(
        _ webView: WKWebView, runJavaScriptTextInputPanelWithPrompt prompt: String,
        defaultText: String?, initiatedByFrame frame: WKFrameInfo
    ) async -> String? {
        nil
    }
}

/// Holds the handler without the web view's controller retaining the stage.
private final class MessageRelay: NSObject, WKScriptMessageHandler {
    weak var stage: VizStage?
    init(_ stage: VizStage) { self.stage = stage }

    func userContentController(_ controller: WKUserContentController, didReceive message: WKScriptMessage) {
        MainActor.assumeIsolated { stage?.received(message) }
    }
}

/// The track a visualizer frame names. No artwork or portraits yet.
struct VizTrack: Equatable, Sendable {
    var id: String?
    var title = ""
    var album: String?
    var artists: [String] = []
    var artColors: [String] = []

    var json: [String: Any] {
        [
            "id": id ?? NSNull(), "title": title, "album": album ?? NSNull(), "artists": artists,
            "artColors": artColors,
        ]
    }
}
