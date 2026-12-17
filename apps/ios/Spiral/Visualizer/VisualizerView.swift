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
        let track = player.current.map {
            VizTrack(
                id: $0.id, title: $0.title, album: $0.album,
                artists: [$0.artist].compactMap { $0 })
        } ?? VizTrack()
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
    private var stage: VizStage?
    private var making = false
    private var scene: VisualizerView.Scene?
    private var link: CADisplayLink?
    /// Process terminations in a row without a layer drawing in between.
    private var terminations = 0

    func show(_ scene: VisualizerView.Scene) {
        guard scene != self.scene else { return }
        self.scene = scene
        if let stage {
            present(scene, on: stage)
        } else if !making {
            making = true
            Task { await makeStage() }
        }
    }

    private func makeStage() async {
        guard let stage = await VizStage.make() else { return }
        self.stage = stage
        stage.webView.frame = bounds
        stage.webView.autoresizingMask = [.flexibleWidth, .flexibleHeight]
        addSubview(stage.webView)
        stage.onStatus = { [weak self] status in self?.heard(status) }
        if let scene { present(scene, on: stage) }
        let link = CADisplayLink(target: self, selector: #selector(tick))
        link.preferredFrameRateRange = CAFrameRateRange(minimum: 30, maximum: 60, preferred: 60)
        link.add(to: .main, forMode: .common)
        self.link = link
    }

    private func present(_ scene: VisualizerView.Scene, on stage: VizStage) {
        stage.show(scene.choice, theme: scene.theme, track: scene.track, reducedMotion: scene.reducedMotion)
    }

    private func heard(_ status: VizStatus) {
        guard let scene else { return }
        switch status {
        case .drawing:
            terminations = 0
        case .restarting:
            break
        case .failed(_, let reason):
            if scene.choice.fromHost { onFailed?(reason) }
        case .processTerminated:
            // Counts as a failure: a visualizer that takes the web process
            // down again and again is stopped like one that throws.
            terminations += 1
            if terminations >= 2, scene.choice.fromHost {
                onFailed?("the web content process stopped")
            } else if terminations < 3, let stage {
                stage.reload()
                present(scene, on: stage)
            }
        }
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        stage?.resized()
    }

    @objc private func tick() {
        guard let stage, let player, window != nil else { return }
        let frame = player.visualizerFrame()
        stage.push(frame: frame.bytes, playing: frame.playing)
    }

    func tearDown() {
        link?.invalidate()
        link = nil
        stage?.stop()
        stage?.webView.removeFromSuperview()
        stage = nil
    }
}
