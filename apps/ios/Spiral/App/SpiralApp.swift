import SpiralCore
import SwiftUI
import UIKit

@main
struct SpiralApp: App {
    @UIApplicationDelegateAdaptor private var delegate: AppDelegate
    @Environment(\.scenePhase) private var scenePhase

    private var app: AppModel { delegate.app }

    var body: some Scene {
        WindowGroup {
            RootView(app: app)
        }
        .onChange(of: scenePhase) { _, phase in
            // At launch too: the scene becomes active once.
            if phase == .active {
                // First, so the hello it leads to carries it.
                DeviceShape.saveCurrent()
                app.becameActive()
            }
            if phase == .background {
                app.enteredBackground()
                BackgroundRefresh.schedule()
            }
        }
    }
}

/// Owns the app model, so it exists when iOS launches the app in the
/// background with no scene (to deliver finished downloads), and hands the
/// download session's events to it.
final class AppDelegate: NSObject, UIApplicationDelegate {
    @MainActor lazy var app = AppModel()

    func application(
        _ application: UIApplication,
        didFinishLaunchingWithOptions launchOptions: [UIApplication.LaunchOptionsKey: Any]? = nil
    ) -> Bool {
        Theme.registerFonts()
        // The session before the background session, so iOS's events find
        // the download engine waiting.
        _ = app
        _ = BackgroundDownloads.shared
        BackgroundRefresh.register { [weak self] in await self?.app.refresh() }
        return true
    }

    func application(
        _ application: UIApplication,
        handleEventsForBackgroundURLSession identifier: String,
        completionHandler: @escaping () -> Void
    ) {
        guard identifier == BackgroundDownloads.identifier else {
            completionHandler()
            return
        }
        nonisolated(unsafe) let completion = completionHandler
        BackgroundDownloads.shared.handleEvents { completion() }
    }
}

/// The welcome on first launch, or else a splash carrying on from the launch
/// screen; under them, pairing until a host is saved (or after it removed
/// this device), then the library.
struct RootView: View {
    let app: AppModel

    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var splashing = true

    var body: some View {
        let welcoming = app.welcome.isPresented
        let covered = welcoming || splashing
        ZStack {
            content
                // Settles into place as the welcome or splash lifts off it.
                .scaleEffect(covered && !reduceMotion ? 0.94 : 1)
                .opacity(covered ? 0 : 1)
                .allowsHitTesting(!covered)
            if splashing && !welcoming {
                LaunchSplash {
                    withAnimation(.smooth(duration: 0.6)) { splashing = false }
                }
                .transition(.asymmetric(
                    insertion: .identity,
                    removal: reduceMotion ? .opacity : .opacity.combined(with: .scale(scale: 1.06))
                ))
                .zIndex(2)
            }
            if welcoming {
                WelcomeView(flow: app.welcome, pairing: app.pairing) {
                    withAnimation(.smooth(duration: 0.8)) {
                        app.welcome.finish()
                        // The welcome stood in for it.
                        splashing = false
                    }
                }
                .id(app.welcome.run)
                .transition(.asymmetric(insertion: .identity, removal: .opacity.combined(with: .scale(scale: 1.06))))
                .zIndex(1)
            }
        }
        // The splash carries on from the launch screen and the welcome's mark
        // and art are drawn for it, so both are always Sprig Dark. The
        // computer's theme takes over as they lift.
        .theme(covered ? .builtIn : app.theme)
    }

    @ViewBuilder private var content: some View {
        if let session = app.session, !app.removed {
            LibraryTabs(session: session, pairing: app.pairing, welcome: app.welcome)
                .environment(\.artworkStore, session.artwork)
                .environment(\.play, PlayAction { tracks, start, shuffled in
                    session.player.play(tracks, startingAt: start, shuffled: shuffled)
                })
        } else {
            PairingView(model: app.pairing, session: app.session, welcome: app.welcome)
                .alert(
                    "Couldn't Open the Library",
                    isPresented: Binding(get: { app.openError != nil }, set: { if !$0 { app.dismissOpenError() } })
                ) {
                    Button("OK", role: .cancel) {}
                } message: {
                    Text(app.openError ?? "")
                }
        }
    }
}

/// What a track tap, Play or Shuffle does: starts the session's player on a
/// list. Does nothing outside a library.
struct PlayAction: Sendable {
    let run: @MainActor @Sendable (_ queue: [TrackInfo], _ start: Int?, _ shuffled: Bool) -> Void

    /// Plays `queue` in order from `start`.
    @MainActor func callAsFunction(_ queue: [TrackInfo], startingAt start: Int) {
        run(queue, start, false)
    }

    /// Plays all of `queue` in random order.
    @MainActor func shuffle(_ queue: [TrackInfo]) {
        run(queue, nil, true)
    }

    static let none = PlayAction { _, _, _ in }
}

extension EnvironmentValues {
    @Entry var artworkStore: ArtworkStore?
    @Entry var play: PlayAction = .none
}
