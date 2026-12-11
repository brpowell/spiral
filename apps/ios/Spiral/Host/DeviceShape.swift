import UIKit

/// `DeviceShape` in `libs/sync/src/pairing.rs`: roughly what this device
/// looks like, for the host to draw a generic one. Never the model.
struct DeviceShape: Codable, Equatable, Sendable {
    enum Kind: String, Codable {
        case phone, tablet
    }

    enum Front: String, Codable {
        case pill, homeButton = "home_button", plain
    }

    let kind: Kind
    /// Width and height in pixels, held upright.
    let screen: [Int]
    let front: Front

    /// `insets` are the window's safe area, in points, either way up. iOS
    /// doesn't say what cuts into the screen, but it keeps content clear of a
    /// notch or island by 44 points or more, and of a plain status bar by 24
    /// at most. Without a home button there's a home indicator, which keeps
    /// content clear of the bottom: so a screen with neither is plain, like a
    /// modern iPad's.
    init(kind: Kind, screen: CGSize, insets: UIEdgeInsets) {
        self.kind = kind
        self.screen = [Int(screen.width), Int(screen.height)]
        front = if max(insets.top, insets.left, insets.right) >= 40 {
            .pill
        } else if insets.bottom > 0 {
            .plain
        } else {
            .homeButton
        }
    }

    private static let key = "deviceShape"

    /// The shape last seen. Kept, because a hello can come from the
    /// background, where there's no window to ask.
    static func saved(in defaults: UserDefaults = .standard) -> DeviceShape? {
        defaults.data(forKey: key).flatMap { try? JSONDecoder().decode(DeviceShape.self, from: $0) }
    }

    func save(in defaults: UserDefaults = .standard) {
        defaults.set(try? JSONEncoder().encode(self), forKey: Self.key)
    }

    /// Saves the shape of the screen the app's window is on, if it has one.
    @MainActor static func saveCurrent() {
        let scenes = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
        guard let scene = scenes.first(where: { $0.activationState == .foregroundActive }) ?? scenes.first,
              let window = scene.keyWindow ?? scene.windows.first
        else { return }
        DeviceShape(
            kind: UIDevice.current.userInterfaceIdiom == .pad ? .tablet : .phone,
            screen: scene.screen.nativeBounds.size, insets: window.safeAreaInsets
        ).save()
    }
}
