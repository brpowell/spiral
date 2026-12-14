import SwiftUI
import UIKit

/// Carries on from the launch screen when the welcome doesn't: the same glyph
/// in the same place, held a moment, then lifted away to show the app. The
/// launch screen (`UILaunchScreen` in Info.plist) draws the reveal's first
/// frame, and this draws it again, so the hand-over doesn't jump.
struct LaunchSplash: View {
    /// Called when the splash should leave. The caller animates the removal.
    let onFinish: () -> Void

    /// How long the glyph holds before lifting, while the app settles under it.
    static let hold: Duration = .milliseconds(350)

    @State private var player = RevealPlayer()

    var body: some View {
        GeometryReader { geometry in
            let metrics = WelcomeMetrics(
                size: geometry.size, safeArea: geometry.safeAreaInsets,
                isPad: UIDevice.current.userInterfaceIdiom == .pad
            )
            let width = metrics.introLogoWidth
            ZStack(alignment: .topLeading) {
                Color(.systemBackground)
                LogoRevealView(player: player)
                    .frame(width: width, height: width / (SpiralMark.lockupFrame.width / SpiralMark.lockupFrame.height))
                    .position(metrics.screenCenter)
            }
            .ignoresSafeArea()
        }
        .allowsHitTesting(false)
        .accessibilityHidden(true)
        .task {
            try? await Task.sleep(for: Self.hold)
            guard !Task.isCancelled else { return }
            onFinish()
        }
    }
}
