import Foundation
import Observation

/// The first-run welcome: whether to show it, and which step it's on.
///
///     intro ─ Yes ─────────────────────▶ scan ─▶ verify ─▶ ready
///       └── Not yet ─▶ getDesktop ─────▲
///
/// Shown until finished once. Developers can bring it back with Show Welcome
/// Again on the Computer tab (debug builds), or by launching with
/// `-SpiralShowWelcome` (Xcode: Edit Scheme › Run › Arguments, or
/// `xcrun simctl launch booted com.spiralpowered.music -SpiralShowWelcome`).
@MainActor
@Observable
final class WelcomeFlow {
    enum Step: Hashable {
        /// What Spiral is, and whether they have the desktop app.
        case intro
        /// Where to get the desktop app, and how far to take its setup.
        case getDesktop
        /// Scan the computer's pairing code.
        case scan
        /// Check the code the computer shows, and approve there.
        case verify
        /// Paired: on into the library.
        case ready
    }

    static let completedKey = "welcome.completed"
    static let showArgument = "-SpiralShowWelcome"

    /// True while the welcome covers the app.
    private(set) var isPresented: Bool
    /// Bumped on every presentation, so the views start over (the reveal too).
    private(set) var run = 0
    /// The steps taken, so Back retraces them. Never empty.
    private(set) var history: [Step] = [.intro]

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

    var step: Step { history[history.count - 1] }

    /// Back is there until pairing starts: a code shown on both screens, or
    /// done, has nothing to go back to.
    var canGoBack: Bool {
        history.count > 1 && step != .verify && step != .ready
    }

    /// The intro's answer: on to scanning, or to getting the desktop app.
    func answer(hasDesktop: Bool) {
        guard step == .intro else { return }
        history.append(hasDesktop ? .scan : .getDesktop)
    }

    /// The desktop app is open at its connect step.
    func readyToScan() {
        guard step == .getDesktop else { return }
        history.append(.scan)
    }

    /// A code was read and the computer is asking to approve it.
    func confirming() {
        guard step == .scan else { return }
        history.append(.verify)
    }

    /// The computer declined, or the wait ran out: scan again.
    func confirmFailed() {
        guard step == .verify else { return }
        history.removeLast()
    }

    /// Paired, from scanning or verifying. Back can't undo it.
    func paired() {
        guard step == .scan || step == .verify else { return }
        history = [.ready]
    }

    #if DEBUG
    /// Debug only: from the last step back to scanning, to watch the move to
    /// the last step again.
    func replayFromScan() {
        guard step == .ready else { return }
        history = [.intro, .scan]
    }
    #endif

    func back() {
        guard canGoBack else { return }
        history.removeLast()
    }

    /// Done: remember it, and hand over to the app.
    func finish() {
        defaults.set(true, forKey: Self.completedKey)
        isPresented = false
    }

    /// Show the welcome again from the start, as on a first launch.
    func reset() {
        defaults.removeObject(forKey: Self.completedKey)
        history = [.intro]
        run += 1
        isPresented = true
    }
}
