import Foundation
import Observation

/// The first-run welcome: whether to show it, and which step it's on.
///
/// Shown until finished once. Developers can bring it back with Show Welcome
/// Again on the Computer tab (debug builds), or by launching with
/// `-SpiralShowWelcome` (Xcode: Edit Scheme › Run › Arguments, or
/// `xcrun simctl launch booted com.spiralpowered.music -SpiralShowWelcome`).
@MainActor
@Observable
final class WelcomeFlow {
    enum Step: Hashable {
        /// Pair with the computer: the first screen.
        case connect
        /// Get the desktop app, for someone who doesn't have it yet.
        case getDesktop
        /// Paired: on into the library.
        case ready
    }

    static let completedKey = "welcome.completed"
    static let showArgument = "-SpiralShowWelcome"

    /// True while the welcome covers the app.
    private(set) var isPresented: Bool
    /// Bumped on every presentation, so the views start over (the reveal too).
    private(set) var run = 0
    private(set) var stepIndex = 0
    /// Picked "I don't have Spiral on my computer": the download step comes first.
    private(set) var needsDesktop = false

    private let defaults: UserDefaults

    /// - Parameter isPaired: whether a computer was paired before this build
    ///   had a welcome. Those installs skip it.
    init(defaults: UserDefaults = .standard, arguments: [String] = ProcessInfo.processInfo.arguments,
         isPaired: Bool) {
        self.defaults = defaults
        if arguments.contains(Self.showArgument) {
            defaults.removeObject(forKey: Self.completedKey)
        } else if isPaired, !defaults.bool(forKey: Self.completedKey) {
            defaults.set(true, forKey: Self.completedKey)
        }
        isPresented = !defaults.bool(forKey: Self.completedKey)
    }

    var steps: [Step] {
        needsDesktop ? [.getDesktop, .connect, .ready] : [.connect, .ready]
    }

    var step: Step { steps[min(stepIndex, steps.count - 1)] }
    var isFirst: Bool { stepIndex == 0 }
    var isLast: Bool { stepIndex == steps.count - 1 }

    func next() {
        stepIndex = min(stepIndex + 1, steps.count - 1)
    }

    func back() {
        stepIndex = max(stepIndex - 1, 0)
    }

    /// From the connect step: show where to get the desktop app first.
    func showGetDesktop() {
        needsDesktop = true
        stepIndex = 0
    }

    /// Paired from the connect step: straight on to the last.
    func paired() {
        guard step == .connect else { return }
        stepIndex = steps.firstIndex(of: .ready) ?? stepIndex
    }

    /// Done: remember it, and hand over to the app.
    func finish() {
        defaults.set(true, forKey: Self.completedKey)
        isPresented = false
    }

    /// Show the welcome again from the start, as on a first launch.
    func reset() {
        defaults.removeObject(forKey: Self.completedKey)
        stepIndex = 0
        needsDesktop = false
        run += 1
        isPresented = true
    }
}
