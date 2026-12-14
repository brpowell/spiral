import SwiftUI
import UIKit

/// The first-run welcome, over the app: plays the logo reveal, docks the
/// lockup into the corner, then walks through the steps. Mirrors the desktop
/// app's `Onboarding` (`apps/desktop/src/components/Onboarding`).
struct WelcomeView: View {
    let flow: WelcomeFlow
    @ObservedObject var pairing: PairingModel
    /// Called once the user finishes. The caller animates the hand-over.
    let onFinish: () -> Void

    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var player = RevealPlayer()
    @State private var jingle = RevealJingle()
    @State private var docked = false
    /// The first panel waits for the logo to dock; later steps appear at once.
    @State private var navigated = false
    @State private var scanning = false

    /// How long the glyph sits still before the reveal plays.
    static let startDelay: Duration = .seconds(1)
    /// How long the finished lockup holds before it docks.
    static let hold: Duration = .milliseconds(800)
    /// The desktop's dock curve, cubic-bezier(0.22, 1, 0.36, 1).
    static let dock = Animation.timingCurve(0.22, 1, 0.36, 1, duration: 0.8)

    var body: some View {
        GeometryReader { geometry in
            let metrics = WelcomeMetrics(
                size: geometry.size, safeArea: geometry.safeAreaInsets,
                isPad: UIDevice.current.userInterfaceIdiom == .pad
            )
            ZStack(alignment: .topLeading) {
                WelcomeBackground()
                if docked {
                    panel(metrics)
                        .transition(.opacity.combined(with: .offset(y: 16)))
                }
                logo(metrics)
            }
            .ignoresSafeArea()
        }
        .sheet(isPresented: $scanning) {
            ScannerView { code in
                scanning = false
                Task { await pairing.handle(code: code) }
            }
            .ignoresSafeArea()
        }
        .task { await playReveal() }
        .onDisappear { jingle.stop() }
        .onChange(of: pairing.saved != nil) { _, isPaired in
            guard isPaired, flow.step == .connect else { return }
            Task {
                // A beat to see "Connected" before moving on.
                try? await Task.sleep(for: .seconds(1))
                navigate { flow.paired() }
            }
        }
    }

    // MARK: Logo

    private func logo(_ metrics: WelcomeMetrics) -> some View {
        let width = metrics.introLogoWidth
        let height = width / Self.lockupAspect
        let scale = docked ? metrics.dockedLogoWidth / width : 1
        let center = docked
            ? CGPoint(x: metrics.dockedLogoOrigin.x + metrics.dockedLogoWidth / 2,
                      y: metrics.dockedLogoOrigin.y + height * scale / 2)
            : metrics.screenCenter
        return LogoRevealView(player: player)
            .frame(width: width, height: height)
            .scaleEffect(scale)
            .position(center)
            .allowsHitTesting(false)
    }

    private static let lockupAspect = SpiralMark.lockupFrame.width / SpiralMark.lockupFrame.height

    private func playReveal() async {
        let haptics = RevealHaptics()
        player.onCue = { haptics.play($0) }
        if reduceMotion {
            player.finishNow()
            docked = true
            return
        }
        try? await Task.sleep(for: Self.startDelay)
        guard !Task.isCancelled else { return }
        await withCheckedContinuation { continuation in
            player.onFinish = { continuation.resume() }
            player.play()
            jingle.play()
        }
        try? await Task.sleep(for: Self.hold)
        guard !Task.isCancelled else { return }
        withAnimation(Self.dock) { docked = true }
    }

    // MARK: Steps

    private func panel(_ metrics: WelcomeMetrics) -> some View {
        VStack(spacing: 0) {
            Color.clear.frame(height: metrics.headerHeight)
            ScrollView {
                step(metrics)
                    .frame(maxWidth: .infinity, minHeight: metrics.contentMinHeight)
                    .id(flow.step)
                    .transition(.asymmetric(
                        insertion: .opacity.combined(with: .offset(y: 12)),
                        removal: .opacity
                    ))
            }
            .scrollBounceBehavior(.basedOnSize)
            footer
                .padding(.vertical, 16)
        }
        .padding(.horizontal, metrics.horizontalPadding)
        .padding(.bottom, metrics.safeArea.bottom)
        .animation(navigated ? .smooth(duration: 0.45) : nil, value: flow.step)
    }

    @ViewBuilder private func step(_ metrics: WelcomeMetrics) -> some View {
        switch flow.step {
        case .connect:
            WelcomeStepLayout(
                title: "Connect to your computer",
                message: "Spiral plays the music library on your computer. Open Spiral there, choose Connect a Device… from the File menu, and scan the code it shows.",
                split: metrics.isSplit
            ) {
                ConnectControls(pairing: pairing, scan: { scanning = true }, getDesktop: {
                    navigate { flow.showGetDesktop() }
                })
            }
        case .getDesktop:
            WelcomeStepLayout(
                title: "Get Spiral for your computer",
                message: "Your music lives in Spiral on your Mac or PC. Download it there, add your music, then come back to connect.",
                split: metrics.isSplit
            ) {
                GetDesktopControls()
            }
        case .ready:
            WelcomeStepLayout(
                title: "You're all set",
                message: "Your library is on its way. Songs stream from your computer until they're downloaded to this device.",
                split: metrics.isSplit
            ) {
                ReadyControls(hostName: pairing.saved?.hostName)
            }
        }
    }

    private var footer: some View {
        HStack {
            Text("Step \(flow.stepIndex + 1) of \(flow.steps.count)")
                .font(.footnote)
                .foregroundStyle(.secondary)
                .contentTransition(.numericText())
            Spacer()
            if !flow.isFirst {
                Button("Back") { navigate { flow.back() } }
                    .buttonStyle(.bordered)
            }
            Button {
                if flow.isLast { onFinish() } else { navigate { flow.next() } }
            } label: {
                Text(primaryTitle)
            }
            .buttonStyle(.borderedProminent)
            .disabled(flow.step == .connect && pairing.saved == nil)
            .accessibilityIdentifier("welcomeNext")
        }
        .controlSize(.large)
    }

    private var primaryTitle: LocalizedStringKey {
        switch flow.step {
        case .connect: "Next"
        case .getDesktop: "I Have It"
        case .ready: "Start Listening"
        }
    }

    private func navigate(_ change: () -> Void) {
        navigated = true
        withAnimation(.smooth(duration: 0.45)) { change() }
    }
}

/// Sizes for the three layouts the welcome is designed for: iPhone portrait,
/// iPad portrait (both stacked) and iPad landscape (split, like the desktop).
struct WelcomeMetrics {
    let size: CGSize
    let safeArea: EdgeInsets
    var isPad = false

    /// iPhone-sized, or an iPad app in a narrow split.
    var isCompact: Bool { size.width < 600 }
    /// Text on the left, controls on the right.
    var isSplit: Bool { size.width >= 900 && size.width > size.height }

    /// The intro lockup's width. The launch screen draws the reveal's first
    /// frame at these sizes (scripts/make-launch-image.swift), so keep them
    /// in step.
    var introLogoWidth: CGFloat { min(isPad ? 480 : 280, size.width * 0.9) }
    /// The middle of the whole screen, where the launch screen centres its
    /// image. `size` is the safe area; positions count from the screen's
    /// top-left corner.
    var screenCenter: CGPoint {
        CGPoint(x: (safeArea.leading + size.width + safeArea.trailing) / 2,
                y: (safeArea.top + size.height + safeArea.bottom) / 2)
    }
    var dockedLogoWidth: CGFloat { isCompact ? 104 : 120 }
    var horizontalPadding: CGFloat { isCompact ? 24 : 56 }
    var dockedLogoOrigin: CGPoint {
        // The lockup's frame has clear space on the left; pull it in to line up.
        CGPoint(x: horizontalPadding - dockedLogoWidth * 0.06, y: safeArea.top + (isCompact ? 12 : 30))
    }
    var headerHeight: CGFloat {
        dockedLogoOrigin.y + dockedLogoWidth / (SpiralMark.lockupFrame.width / SpiralMark.lockupFrame.height) + 8
    }
    /// Keeps a short step centred in the space between header and footer.
    var contentMinHeight: CGFloat {
        max(0, size.height - headerHeight - safeArea.bottom - 80)
    }
}

/// Title and message, then the step's controls: side by side when split,
/// stacked and centred otherwise.
struct WelcomeStepLayout<Controls: View>: View {
    let title: LocalizedStringKey
    let message: LocalizedStringKey
    let split: Bool
    @ViewBuilder let controls: Controls

    var body: some View {
        if split {
            HStack(alignment: .center, spacing: 64) {
                VStack(alignment: .leading, spacing: 16) {
                    titleText
                    messageText
                }
                .frame(maxWidth: 440, alignment: .leading)
                controls
                    .frame(maxWidth: 440)
            }
            .frame(maxWidth: .infinity)
        } else {
            VStack(spacing: 28) {
                VStack(spacing: 12) {
                    titleText
                    messageText
                }
                .multilineTextAlignment(.center)
                controls
            }
            .frame(maxWidth: 520)
            .padding(.vertical, 24)
        }
    }

    private var titleText: some View {
        Text(title)
            .font(.system(.largeTitle, design: .rounded, weight: .bold))
            .fixedSize(horizontal: false, vertical: true)
    }

    private var messageText: some View {
        Text(message)
            .font(.body)
            .foregroundStyle(.secondary)
            .fixedSize(horizontal: false, vertical: true)
    }
}

// MARK: - Step controls

private struct ConnectControls: View {
    @ObservedObject var pairing: PairingModel
    let scan: () -> Void
    let getDesktop: () -> Void

    var body: some View {
        VStack(spacing: 16) {
            WelcomeCard {
                status
                    .frame(maxWidth: .infinity, minHeight: 56)
            }
            if pairing.saved == nil {
                Button(action: scan) {
                    Label("Scan Code", systemImage: "qrcode.viewfinder")
                        .frame(maxWidth: .infinity)
                }
                .buttonStyle(.borderedProminent)
                .controlSize(.large)
                .disabled(pairing.isBusy)
                .accessibilityIdentifier("welcomeScan")
                // Uses the code without showing it: it holds the pairing secret.
                PasteButton(payloadType: String.self) { strings in
                    if let code = strings.first { Task { @MainActor in await pairing.handle(code: code) } }
                }
                .disabled(pairing.isBusy)
                Button("Don't have Spiral on your computer?", action: getDesktop)
                    .font(.footnote)
                    .padding(.top, 4)
            }
        }
    }

    @ViewBuilder private var status: some View {
        if let saved = pairing.saved, !pairing.isBusy {
            Label("Connected to \(saved.hostName)", systemImage: "checkmark.circle.fill")
                .foregroundStyle(.green)
        } else {
            switch pairing.phase {
            case .idle, .succeeded:
                Label("Waiting for a code", systemImage: "desktopcomputer")
                    .foregroundStyle(.secondary)
            case .busy(let text):
                HStack(spacing: 10) { ProgressView(); Text(text) }
            case .waitingForConfirm(let text, let code):
                VStack(spacing: 8) {
                    Text(text).font(.subheadline.bold())
                    Text(code.map(String.init).joined(separator: " "))
                        .font(.system(size: 34, weight: .semibold, design: .monospaced))
                        .accessibilityLabel("Code: \(code.map(String.init).joined(separator: " "))")
                }
            case .failed(let text):
                Label(text, systemImage: "exclamationmark.triangle.fill")
                    .foregroundStyle(.red)
            }
        }
    }
}

private struct GetDesktopControls: View {
    static let downloads = URL(string: "https://spiralpowered.com/downloads")!
    @State private var copied = false

    var body: some View {
        VStack(spacing: 16) {
            WelcomeCard {
                VStack(spacing: 6) {
                    Image(systemName: "laptopcomputer.and.arrow.down")
                        .font(.system(size: 40))
                        .foregroundStyle(SpiralMark.accent)
                    Text("spiralpowered.com/downloads")
                        .font(.headline)
                        .textSelection(.enabled)
                }
                .frame(maxWidth: .infinity)
                .padding(.vertical, 8)
            }
            // On a phone, the link is most useful on the computer.
            ShareLink(item: Self.downloads) {
                Label("Send Link to Your Computer", systemImage: "square.and.arrow.up")
                    .frame(maxWidth: .infinity)
            }
            .buttonStyle(.borderedProminent)
            .controlSize(.large)
            Button {
                UIPasteboard.general.url = Self.downloads
                copied = true
            } label: {
                Label(copied ? "Copied" : "Copy Link", systemImage: copied ? "checkmark" : "doc.on.doc")
                    .contentTransition(.symbolEffect(.replace))
            }
        }
    }
}

private struct ReadyControls: View {
    let hostName: String?

    var body: some View {
        WelcomeCard {
            VStack(spacing: 8) {
                Image(systemName: "checkmark.circle.fill")
                    .font(.system(size: 44))
                    .foregroundStyle(SpiralMark.accent)
                    .symbolEffect(.bounce, value: hostName)
                if let hostName {
                    Text("Connected to \(hostName)").font(.headline)
                }
            }
            .frame(maxWidth: .infinity)
            .padding(.vertical, 8)
        }
    }
}

private struct WelcomeCard<Content: View>: View {
    @ViewBuilder let content: Content

    var body: some View {
        content
            .padding(20)
            .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 20, style: .continuous))
    }
}

/// Like the desktop's page fill: the surface colour in the top corner, easing
/// into the background. It fades in over the plain background the launch
/// screen shows.
struct WelcomeBackground: View {
    @State private var shown = false

    var body: some View {
        ZStack {
            Color(.systemBackground)
            LinearGradient(
                stops: [
                    .init(color: Color(.secondarySystemBackground), location: 0),
                    .init(color: Color(.systemBackground), location: 0.38),
                ],
                startPoint: .topLeading,
                endPoint: .bottomTrailing
            )
            .opacity(shown ? 1 : 0)
        }
        .onAppear { withAnimation(.easeOut(duration: 1)) { shown = true } }
    }
}

/// Taps under the jingle's sounds, felt with the switch on silent too.
@MainActor
private struct RevealHaptics {
    private let rigid = UIImpactFeedbackGenerator(style: .rigid)
    private let soft = UIImpactFeedbackGenerator(style: .soft)
    private let medium = UIImpactFeedbackGenerator(style: .medium)

    init() {
        rigid.prepare()
        soft.prepare()
    }

    func play(_ cue: RevealChoreography.Cue) {
        switch cue {
        case .click: rigid.impactOccurred(intensity: 0.8)
        case .chime(let i): soft.impactOccurred(intensity: 0.4 + 0.15 * Double(i))
        case .swish: soft.impactOccurred(intensity: 0.3)
        case .toss: medium.impactOccurred(intensity: 0.7)
        }
    }
}

// MARK: - Previews

#Preview("iPhone") {
    WelcomePreview()
}

#Preview("iPad landscape", traits: .landscapeLeft) {
    WelcomePreview()
}

private struct WelcomePreview: View {
    @State private var flow = WelcomeFlow(defaults: UserDefaults(suiteName: "welcome-preview")!,
                                          arguments: [WelcomeFlow.showArgument], isPaired: false)
    @StateObject private var pairing = PairingModel()

    var body: some View {
        WelcomeView(flow: flow, pairing: pairing) { flow.reset() }
            .id(flow.run)
    }
}
