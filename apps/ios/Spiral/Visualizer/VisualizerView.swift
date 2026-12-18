import SpiralCore
import SwiftUI
import UIKit

/// The visualizer, drawn from the player's audio: the host's while it works,
/// else the built-in bars.
struct VisualizerView: UIViewRepresentable {
    let player: Player
    let customization: Customization
    @Environment(\.theme) private var theme
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    func makeUIView(context: Context) -> VisualizerHostView {
        let view = VisualizerHostView()
        view.player = player
        view.onFailed = { [weak customization] reason in customization?.visualizerFailed(reason: reason) }
        return view
    }

    func updateUIView(_ view: VisualizerHostView, context: Context) {
        var track = player.current.map {
            VizTrack(
                id: $0.id, title: $0.title, album: $0.album,
                artists: [$0.artist].compactMap { $0 })
        } ?? VizTrack()
        // The cover's colours, or shades of the theme's accent, as on the desktop.
        track.artColors = visualizerArtColors(
            swatches: player.currentArtSwatches, accent: theme.vizTokens["color-accent"] ?? "")
        view.show(Scene(choice: customization.visualizer, theme: theme, track: track, reducedMotion: reduceMotion))
    }

    static func dismantleUIView(_ view: VisualizerHostView, coordinator: ()) {
        view.tearDown()
    }

    struct Scene: Equatable {
        let choice: VisualizerChoice
        let theme: Theme
        let track: VizTrack
        let reducedMotion: Bool
    }
}

/// Holds the web view and pushes a frame on every display refresh.
@MainActor
final class VisualizerHostView: UIView {
    var player: Player?
    var onFailed: ((String) -> Void)?
    /// Read by tests.
    private(set) var stage: VizStage?
    private var making = false
    private var scene: VisualizerView.Scene?
    private var link: CADisplayLink?
    private var powerObservers: [NSObjectProtocol] = []
    private let hold = AnalyserFrameHold()
    /// Whether this view counts as a visualizer on screen, for the player's
    /// audio analysis: it has a page, is in a window, and the app isn't in
    /// the background (a locked phone included).
    private var showing = false {
        didSet { if showing != oldValue { player?.visualizerShown(showing) } }
    }
    private var inBackground = UIApplication.shared.applicationState == .background
    private var appObservers: [NSObjectProtocol] = []
    /// Web process crashes, for every view: a pack can't reset them by being
    /// closed and opened again.
    static var crashes = VizCrashPolicy()

    func show(_ scene: VisualizerView.Scene) {
        guard scene != self.scene else { return }
        let old = self.scene
        self.scene = scene
        // The built-in bars crashed the web process too often: draw nothing.
        guard !Self.crashes.gaveUp(scene.choice.crashKey) else {
            tearDown()
            return
        }
        if let stage {
            if let old, old.choice == scene.choice, old.theme == scene.theme,
                old.reducedMotion == scene.reducedMotion
            {
                // Only the track changed: the layers keep running.
                stage.update(track: scene.track)
            } else {
                present(scene, on: stage)
            }
        } else if !making {
            making = true
            Task { await makeStage() }
        }
    }

    private func makeStage() async {
        let stage = await VizStage.make()
        // Torn down while it was being made.
        guard making, let stage else { return }
        making = false
        self.stage = stage
        stage.webView.frame = bounds
        stage.webView.autoresizingMask = [.flexibleWidth, .flexibleHeight]
        addSubview(stage.webView)
        stage.onStatus = { [weak self] status in self?.heard(status) }
        if let scene { present(scene, on: stage) }
        let link = CADisplayLink(target: self, selector: #selector(tick))
        link.add(to: .main, forMode: .common)
        self.link = link
        UIDevice.current.isBatteryMonitoringEnabled = true
        powerObservers = [.NSProcessInfoPowerStateDidChange, UIDevice.batteryStateDidChangeNotification].map {
            NotificationCenter.default.addObserver(forName: $0, object: nil, queue: .main) { [weak self] _ in
                MainActor.assumeIsolated { self?.pace() }
            }
        }
        pace()
        appObservers = [
            (UIApplication.didEnterBackgroundNotification, true),
            (UIApplication.willEnterForegroundNotification, false),
        ].map { name, background in
            NotificationCenter.default.addObserver(forName: name, object: nil, queue: .main) { [weak self] _ in
                MainActor.assumeIsolated {
                    self?.inBackground = background
                    self?.updateShowing()
                }
            }
        }
        updateShowing()
    }

    override func didMoveToWindow() {
        super.didMoveToWindow()
        updateShowing()
    }

    private func updateShowing() {
        showing = stage != nil && window != nil && !inBackground
    }

    private func pace() {
        let battery = UIDevice.current.batteryState
        link?.preferredFrameRateRange = Self.frameRate(
            lowPower: ProcessInfo.processInfo.isLowPowerModeEnabled,
            charging: battery == .charging || battery == .full)
    }

    /// 60 frames a second cost the visualizer about three times as much
    /// energy as 30 (2D packs draw on the CPU, and the screen can't slow its
    /// refresh), so it draws 60 only while the phone charges.
    nonisolated static func frameRate(lowPower: Bool, charging: Bool) -> CAFrameRateRange {
        lowPower || !charging
            ? CAFrameRateRange(minimum: 30, maximum: 30, preferred: 30)
            : CAFrameRateRange(minimum: 30, maximum: 60, preferred: 60)
    }

    private func present(_ scene: VisualizerView.Scene, on stage: VizStage) {
        stage.show(scene.choice, theme: scene.theme, track: scene.track, reducedMotion: scene.reducedMotion)
    }

    private func heard(_ status: VizStatus) {
        guard let scene else { return }
        switch status {
        case .drawing, .restarting:
            break
        case .failed(_, let reason):
            if scene.choice.fromHost { onFailed?(reason) }
        case .processTerminated:
            processTerminated(scene)
        }
    }

    /// The page is gone. Reload it, and show the same scene again, or the
    /// built-in one once the host's has crashed too often (the fallback
    /// arrives through `show`, and waits for the reload). If the built-in one
    /// crashes too often, draw nothing.
    private func processTerminated(_ scene: VisualizerView.Scene) {
        guard let stage else { return }
        let decision = Self.crashes.crashed(scene.choice.crashKey, at: Date())
        if decision == .giveUp, !scene.choice.fromHost {
            tearDown()
            return
        }
        stage.reload()
        if decision == .giveUp {
            onFailed?("the web content process stopped")
        } else {
            present(scene, on: stage)
        }
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        stage?.resized()
    }

    @objc private func tick() {
        guard let stage, let player, window != nil else { return }
        let frame = player.visualizerFrame()
        // Never nothing: a gap decays like the desktop's analyser does.
        stage.push(frame: hold.frame(frame: frame.bytes, now: CACurrentMediaTime()), playing: frame.playing)
    }

    func tearDown() {
        making = false
        link?.invalidate()
        link = nil
        powerObservers.forEach(NotificationCenter.default.removeObserver)
        powerObservers = []
        appObservers.forEach(NotificationCenter.default.removeObserver)
        appObservers = []
        showing = false
        stage?.stop()
        stage?.webView.removeFromSuperview()
        stage = nil
    }
}
