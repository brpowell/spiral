import SpiralCore
import SwiftUI

@main
struct SpiralApp: App {
    @State private var app = AppModel()
    @Environment(\.scenePhase) private var scenePhase

    var body: some Scene {
        WindowGroup {
            RootView(app: app)
        }
        .onChange(of: scenePhase) { _, phase in
            // At launch too: the scene becomes active once.
            if phase == .active { app.becameActive() }
        }
    }
}

/// Pairing until a host is saved (or after it removed this device), then the library.
struct RootView: View {
    let app: AppModel

    var body: some View {
        if let session = app.session, !app.removed {
            LibraryTabs(session: session, pairing: app.pairing)
                .environment(\.artworkStore, session.artwork)
        } else {
            PairingView(model: app.pairing, session: app.session)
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

/// What a track tap does. Playback is chunk 7: it sets this from the app's
/// player. Until then a tap does nothing.
struct PlayAction: Sendable {
    let run: @MainActor @Sendable (_ queue: [TrackInfo], _ start: Int) -> Void

    @MainActor func callAsFunction(_ queue: [TrackInfo], startingAt start: Int) {
        run(queue, start)
    }

    static let none = PlayAction { _, _ in
        // TODO(chunk 7): start AVPlayer on `queue` at `start`.
    }
}

extension EnvironmentValues {
    @Entry var artworkStore: ArtworkStore?
    @Entry var play: PlayAction = .none
}
