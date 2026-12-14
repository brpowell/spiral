import SwiftUI
import UIKit

/// The first-run welcome, over the app: plays the logo reveal, then walks
/// through pairing with the computer. The lockup stays on screen throughout:
/// the hero on the intro and the last step, small in the header between.
struct WelcomeView: View {
    let flow: WelcomeFlow
    @ObservedObject var pairing: PairingModel
    /// Called once the user finishes. The caller animates the hand-over.
    let onFinish: () -> Void

    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var player = RevealPlayer()
    @State private var jingle = RevealJingle()
    @State private var haptics = RevealHaptics()
    /// The reveal is over and the lockup has left the centre.
    @State private var revealed = false
    /// Which way the last step change went, for the slide.
    @State private var forward = true
    /// Bumped to start the scanner afresh after a failed code.
    @State private var scanAttempt = 0

    /// How long the glyph sits still before the reveal plays.
    static let startDelay: Duration = .seconds(1)
    /// How long the finished lockup holds before it moves.
    static let hold: Duration = .milliseconds(800)
    /// The desktop's dock curve, cubic-bezier(0.22, 1, 0.36, 1).
    static let dock = Animation.timingCurve(0.22, 1, 0.36, 1, duration: 0.8)
    static let pageChange = Animation.smooth(duration: 0.5)

    var body: some View {
        GeometryReader { geometry in
            let metrics = WelcomeMetrics(
                size: geometry.size, safeArea: geometry.safeAreaInsets,
                isPad: UIDevice.current.userInterfaceIdiom == .pad
            )
            ZStack(alignment: .topLeading) {
                WelcomeBackground(revealed: revealed)
                if revealed {
                    page(metrics)
                        .transition(.opacity.combined(with: .offset(y: 16)))
                }
                logo(metrics)
            }
            .ignoresSafeArea()
        }
        .task { await playReveal() }
        .onDisappear {
            jingle.stop()
            haptics.stop()
        }
        .onChange(of: pairing.phase) { _, phase in follow(phase) }
        .onChange(of: pairing.saved != nil) { _, isPaired in
            if isPaired { finishPairing() }
        }
    }

    // MARK: Logo

    private func logo(_ metrics: WelcomeMetrics) -> some View {
        let width = metrics.introLogoWidth
        let height = width / SpiralMark.lockupAspect
        let target = !revealed ? (metrics.introLogoWidth, metrics.screenCenter)
            : Self.isHero(flow.step) ? metrics.heroLogo : metrics.headerLogo
        return LogoRevealView(player: player)
            .frame(width: width, height: height)
            .scaleEffect(target.0 / width)
            .position(target.1)
            .allowsHitTesting(false)
    }

    /// Steps where the lockup is the art.
    static func isHero(_ step: WelcomeFlow.Step) -> Bool {
        step == .intro || step == .ready
    }

    private func playReveal() async {
        let haptics = haptics
        player.onCue = { haptics.play($0) }
        if reduceMotion {
            player.finishNow()
            revealed = true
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
        withAnimation(Self.dock) { revealed = true }
    }

    // MARK: Pages

    private func page(_ metrics: WelcomeMetrics) -> some View {
        VStack(spacing: 0) {
            topBar
                .frame(height: WelcomeMetrics.barHeight)
            step(metrics)
                .id(flow.step)
                .transition(.asymmetric(
                    insertion: .opacity.combined(with: .offset(x: forward ? 28 : -28)),
                    removal: .opacity.combined(with: .offset(x: forward ? -28 : 28))
                ))
        }
        .padding(.top, metrics.safeArea.top)
        .padding(.bottom, metrics.safeArea.bottom)
        .padding(.leading, metrics.safeArea.leading + metrics.horizontalPadding)
        .padding(.trailing, metrics.safeArea.trailing + metrics.horizontalPadding)
    }

    private var topBar: some View {
        HStack {
            if flow.canGoBack {
                Button {
                    navigate(forward: false) { flow.back() }
                } label: {
                    Image(systemName: "chevron.left")
                        .font(.system(size: 17, weight: .semibold))
                        .foregroundStyle(Brand.text)
                        .frame(width: 44, height: 44)
                        .background(Brand.buttonFace, in: Circle())
                        .overlay(Circle().strokeBorder(Brand.border))
                }
                .accessibilityLabel("Back")
                .transition(.opacity)
            }
            Spacer()
        }
    }

    @ViewBuilder private func step(_ metrics: WelcomeMetrics) -> some View {
        switch flow.step {
        case .intro:
            WelcomeStepPage(
                metrics: metrics,
                lead: "Spiral lets you seamlessly manage and listen to your own music from your devices.",
                title: "Have you downloaded Spiral for your computer yet?"
            ) {
                Color.clear
            } note: {
                EmptyView()
            } actions: {
                WelcomeActions {
                    Button("Not yet") { navigate { flow.answer(hasDesktop: false) } }
                        .buttonStyle(.brandSecondary)
                        .accessibilityIdentifier("welcomeNotYet")
                    Button("Yes") { navigate { flow.answer(hasDesktop: true) } }
                        .buttonStyle(.brandPrimary)
                        .accessibilityIdentifier("welcomeYes")
                }
            }
        case .getDesktop:
            WelcomeStepPage(
                metrics: metrics,
                title: "Get Spiral for your computer",
                message: "Go to [spiralpowered.com](https://spiralpowered.com/downloads) and download the desktop app for free.\n\nContinue through setup until you reach \u{201C}Connect your device\u{201D}."
            ) {
                DesktopArt()
            } note: {
                EmptyView()
            } actions: {
                WelcomeActions {
                    // On a phone, the link is most useful on the computer.
                    ShareLink(item: DesktopArt.downloads) {
                        Label("Send link", systemImage: "square.and.arrow.up")
                    }
                    .buttonStyle(.brandSecondary)
                    Button("Okay, I\u{2019}m there") { navigate { flow.readyToScan() } }
                        .buttonStyle(.brandPrimary)
                        .accessibilityIdentifier("welcomeAtSetup")
                }
            }
        case .scan:
            WelcomeStepPage(
                metrics: metrics,
                title: "Scan the code on your computer",
                message: "Point the camera at the QR code to pair with your library."
            ) {
                ScanArt(pairing: pairing, attempt: scanAttempt, side: metrics.artSide) {
                    pairing.clearFailure()
                    scanAttempt += 1
                }
            } note: {
                ScanNote(pairing: pairing)
            } actions: {
                if pairing.saved != nil {
                    WelcomeActions {
                        Button("Continue") { navigate { flow.paired() } }
                            .buttonStyle(.brandPrimary)
                    }
                }
            }
        case .verify:
            WelcomeStepPage(
                metrics: metrics,
                title: "Check the code",
                message: "Make sure this code matches the one on your computer, then click Approve there."
            ) {
                CodeArt(code: pairing.confirmCode ?? "", compact: metrics.isCompact)
            } note: {
                HStack(spacing: 10) {
                    ProgressView().tint(Brand.textSecondary)
                    Text("Waiting for your computer\u{2026}")
                }
                .font(Brand.font(15, relativeTo: .subheadline))
                .foregroundStyle(Brand.textSecondary)
            } actions: {
                EmptyView()
            }
        case .ready:
            WelcomeStepPage(
                metrics: metrics,
                title: "You\u{2019}re all set",
                message: "Stream your library at home, and download what you want to take on the go."
            ) {
                Color.clear
            } note: {
                if let host = pairing.saved?.hostName {
                    ConnectedChip(hostName: host)
                }
            } actions: {
                WelcomeActions {
                    Button("Browse your library", action: onFinish)
                        .buttonStyle(.brandPrimary)
                        .accessibilityIdentifier("welcomeFinish")
                }
            }
        }
    }

    // MARK: Pairing

    private func follow(_ phase: PairingModel.Phase) {
        switch phase {
        case .waitingForConfirm:
            navigate { flow.confirming() }
        case .failed:
            if flow.step == .verify {
                UINotificationFeedbackGenerator().notificationOccurred(.error)
                navigate(forward: false) { flow.confirmFailed() }
            }
        default:
            break
        }
    }

    private func finishPairing() {
        guard flow.step == .scan || flow.step == .verify else { return }
        UINotificationFeedbackGenerator().notificationOccurred(.success)
        Task {
            // A beat to see it land before moving on.
            try? await Task.sleep(for: .milliseconds(600))
            navigate { flow.paired() }
        }
    }

    private func navigate(forward: Bool = true, _ change: () -> Void) {
        self.forward = forward
        withAnimation(Self.pageChange) { change() }
    }
}

extension SpiralMark {
    static let lockupAspect = lockupFrame.width / lockupFrame.height
}

extension PairingModel {
    /// The check code while the computer is asking to approve, else nil.
    var confirmCode: String? {
        if case .waitingForConfirm(_, let code) = phase { return code }
        return nil
    }
}

// MARK: - Layout

/// Sizes for the three layouts the welcome is designed for: iPhone portrait,
/// iPad portrait (both stacked: art over text) and iPad landscape (split:
/// text beside art). Positions count from the screen's top-left corner;
/// `size` is the safe area.
struct WelcomeMetrics {
    let size: CGSize
    let safeArea: EdgeInsets
    var isPad = false

    static let barHeight: CGFloat = 56
    static let splitGap: CGFloat = 64

    /// iPhone-sized, or an iPad app in a narrow split.
    var isCompact: Bool { size.width < 600 }
    /// Text on the left, art on the right.
    var isSplit: Bool { size.width >= 900 && size.width > size.height }
    var horizontalPadding: CGFloat { isCompact ? 24 : 56 }
    var contentWidth: CGFloat { size.width - 2 * horizontalPadding }

    /// The intro lockup's width. The launch screen draws the reveal's first
    /// frame at these sizes (scripts/make-launch-image.swift), so keep them
    /// in step.
    var introLogoWidth: CGFloat { min(isPad ? 480 : 280, size.width * 0.9) }
    /// The middle of the whole screen, where the launch screen centres its
    /// image.
    var screenCenter: CGPoint {
        CGPoint(x: (safeArea.leading + size.width + safeArea.trailing) / 2,
                y: (safeArea.top + size.height + safeArea.bottom) / 2)
    }

    // The art area: above the text when stacked, beside it when split.

    var artHeight: CGFloat {
        isSplit ? size.height - Self.barHeight : min(size.height * (isCompact ? 0.38 : 0.42), 480)
    }
    var splitTextWidth: CGFloat { min(440, contentWidth * 0.45) }
    var artWidth: CGFloat { isSplit ? contentWidth - splitTextWidth - Self.splitGap : contentWidth }
    var artCenter: CGPoint {
        let top = safeArea.top + Self.barHeight
        let left = safeArea.leading + horizontalPadding
        return isSplit
            ? CGPoint(x: left + splitTextWidth + Self.splitGap + artWidth / 2, y: top + artHeight / 2)
            : CGPoint(x: left + contentWidth / 2, y: top + artHeight / 2)
    }
    /// The side of a square that sits well in the art area.
    var artSide: CGFloat { min(artWidth, artHeight - 24, isCompact ? 280 : 360) }

    /// The lockup as the art, on the intro and the last step.
    var heroLogo: (CGFloat, CGPoint) {
        (min(isCompact ? 280 : 440, artWidth * 0.9), artCenter)
    }
    /// The lockup in the header, between.
    var headerLogo: (CGFloat, CGPoint) {
        (isCompact ? 104 : 120,
         CGPoint(x: safeArea.leading + size.width / 2, y: safeArea.top + Self.barHeight / 2))
    }
}

/// One step: art and text, stacked or side by side, actions at the bottom.
struct WelcomeStepPage<Art: View, Note: View, Actions: View>: View {
    let metrics: WelcomeMetrics
    var lead: LocalizedStringKey?
    let title: LocalizedStringKey
    var message: LocalizedStringKey?
    @ViewBuilder let art: Art
    @ViewBuilder var note: Note
    @ViewBuilder var actions: Actions

    init(
        metrics: WelcomeMetrics, lead: LocalizedStringKey? = nil,
        title: LocalizedStringKey, message: LocalizedStringKey? = nil,
        @ViewBuilder art: () -> Art, @ViewBuilder note: () -> Note,
        @ViewBuilder actions: () -> Actions
    ) {
        self.metrics = metrics
        self.lead = lead
        self.title = title
        self.message = message
        self.art = art()
        self.note = note()
        self.actions = actions()
    }

    var body: some View {
        if metrics.isSplit {
            HStack(spacing: WelcomeMetrics.splitGap) {
                VStack(alignment: .leading, spacing: 32) {
                    Spacer(minLength: 0)
                    text(alignment: .leading)
                    actions
                    Spacer(minLength: 0)
                }
                .frame(width: metrics.splitTextWidth)
                art.frame(width: metrics.artWidth, height: metrics.artHeight)
            }
        } else {
            VStack(spacing: 0) {
                art.frame(width: metrics.contentWidth, height: metrics.artHeight)
                ScrollView {
                    VStack(spacing: 32) {
                        text(alignment: .center)
                        // On iPad the buttons follow the text; on iPhone they
                        // sit at the bottom, in reach of a thumb.
                        if !metrics.isCompact { actions }
                    }
                    .frame(maxWidth: 520)
                    .frame(maxWidth: .infinity)
                    .padding(.top, metrics.isCompact ? 8 : 24)
                }
                .scrollBounceBehavior(.basedOnSize)
                if metrics.isCompact {
                    actions
                        .padding(.vertical, 16)
                }
            }
        }
    }

    private func text(alignment: HorizontalAlignment) -> some View {
        let textAlignment: TextAlignment = alignment == .center ? .center : .leading
        return VStack(alignment: alignment, spacing: 14) {
            if let lead {
                Text(lead)
                    .font(Brand.font(metrics.isCompact ? 18 : 20, relativeTo: .body))
                    .foregroundStyle(Brand.textSecondary)
                    .padding(.bottom, 6)
            }
            Text(title)
                .font(Brand.font(metrics.isCompact ? 30 : 36, weight: 700, relativeTo: .title1))
                .tracking(-0.02 * (metrics.isCompact ? 30 : 36))
                .foregroundStyle(Brand.text)
            if let message {
                Text(message)
                    .font(Brand.font(metrics.isCompact ? 17 : 18, relativeTo: .body))
                    .lineSpacing(4)
                    .foregroundStyle(Brand.textSecondary)
                    .tint(Brand.accent)
            }
            note
                .padding(.top, 6)
        }
        .multilineTextAlignment(textAlignment)
        .fixedSize(horizontal: false, vertical: true)
    }
}

/// A step's buttons: side by side when they fit, else stacked.
struct WelcomeActions<Content: View>: View {
    @ViewBuilder let content: Content

    var body: some View {
        ViewThatFits(in: .horizontal) {
            HStack(spacing: 12) { content }
            VStack(spacing: 12) { content }
        }
    }
}

/// The desktop's page fill: the surface in the top corner, easing into the
/// page. It fades in once the reveal is over, from the plain page the launch
/// screen shows.
struct WelcomeBackground: View {
    var revealed = true

    var body: some View {
        ZStack {
            Brand.background
            Rectangle()
                .fill(Brand.pageFill)
                .opacity(revealed ? 1 : 0)
                .animation(.easeOut(duration: 1.2), value: revealed)
        }
    }
}

// MARK: - Art

/// A browser window on spiralpowered.com: where to get the desktop app.
private struct DesktopArt: View {
    static let downloads = URL(string: "https://spiralpowered.com/downloads")!

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 6) {
                ForEach(0..<3, id: \.self) { _ in
                    Circle().fill(Brand.border).frame(width: 9, height: 9)
                }
                Text("spiralpowered.com")
                    .font(Brand.font(13, weight: 500, relativeTo: .caption1))
                    .foregroundStyle(Brand.textSecondary)
                    .padding(.vertical, 5)
                    .padding(.horizontal, 14)
                    .background(Brand.background, in: Capsule())
                    .frame(maxWidth: .infinity)
                Color.clear.frame(width: 39, height: 9)
            }
            .padding(12)
            Divider().overlay(Brand.border)
            VStack(spacing: 14) {
                RoundedRectangle(cornerRadius: 64 * 0.21, style: .continuous)
                    .fill(Color(rgb: 0x202C0C))
                    .frame(width: 64, height: 64)
                    .overlay { SpiralGlyph.onTile.padding(14) }
                Text("Spiral for your computer")
                    .font(Brand.font(17, weight: 500, relativeTo: .headline))
                    .foregroundStyle(Brand.text)
                Label("Download", systemImage: "arrow.down")
                    .font(Brand.font(14, weight: 600, relativeTo: .subheadline))
                    .foregroundStyle(Brand.onAccent)
                    .padding(.vertical, 8)
                    .padding(.horizontal, 18)
                    .background(Brand.accent, in: Capsule())
            }
            .padding(.vertical, 24)
            .frame(maxWidth: .infinity)
        }
        .frame(maxWidth: 300)
        .background(Brand.surfaceRaised, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(Brand.border))
        .compositingGroup()
        .shadow(color: Color.black.opacity(0.35), radius: 22, y: 8)
        .accessibilityHidden(true)
    }
}

/// The camera, in a rounded viewfinder with leaf corners. It covers itself
/// while the computer answers, and when a code fails.
private struct ScanArt: View {
    @ObservedObject var pairing: PairingModel
    let attempt: Int
    let side: CGFloat
    let retry: () -> Void

    var body: some View {
        ZStack {
            if pairing.saved == nil {
                ScannerView { code in
                    Task { await pairing.handle(code: code) }
                }
                .id(attempt)
            }
            cover
        }
        .frame(width: side, height: side)
        .background(Color(rgb: 0x131A07))
        .clipShape(RoundedRectangle(cornerRadius: 28, style: .continuous))
        .overlay { ViewfinderCorners().stroke(Brand.accent, style: StrokeStyle(lineWidth: 5, lineCap: .round)) }
        .compositingGroup()
        .shadow(color: Color.black.opacity(0.35), radius: 22, y: 8)
    }

    @ViewBuilder private var cover: some View {
        if let saved = pairing.saved, !pairing.isBusy {
            coverPanel {
                Image(systemName: "checkmark.circle.fill")
                    .font(.system(size: 44))
                    .foregroundStyle(Brand.accent)
                Text("Connected to \(saved.hostName)")
            }
        } else {
            switch pairing.phase {
            case .busy(let text):
                coverPanel {
                    ProgressView().tint(Color(rgb: 0xF6EDD6)).controlSize(.large)
                    Text(text)
                }
            case .failed(let text):
                coverPanel {
                    Image(systemName: "exclamationmark.triangle.fill")
                        .font(.system(size: 34))
                        .foregroundStyle(Brand.accent)
                    Text(text)
                        .font(Brand.font(15, relativeTo: .subheadline))
                    Button("Scan again", action: retry)
                        .buttonStyle(BrandButtonStyle(kind: .primary))
                        .fixedSize()
                        .padding(.top, 4)
                }
            default:
                EmptyView()
            }
        }
    }

    private func coverPanel(@ViewBuilder _ content: () -> some View) -> some View {
        VStack(spacing: 14) { content() }
            .font(Brand.font(16, weight: 500, relativeTo: .body))
            .foregroundStyle(Color(rgb: 0xF6EDD6))
            .multilineTextAlignment(.center)
            .padding(24)
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .background(.ultraThinMaterial)
            .background(Color(rgb: 0x131A07).opacity(0.7))
            .environment(\.colorScheme, .dark)
            .transition(.opacity)
    }
}

/// Four rounded corner brackets, inset from the frame.
private struct ViewfinderCorners: Shape {
    func path(in rect: CGRect) -> Path {
        let inset: CGFloat = 18, length = min(rect.width, rect.height) * 0.14, radius: CGFloat = 14
        let r = rect.insetBy(dx: inset, dy: inset)
        var path = Path()
        for (corner, dx, dy) in [(CGPoint(x: r.minX, y: r.minY), 1.0, 1.0), (CGPoint(x: r.maxX, y: r.minY), -1.0, 1.0),
                                 (CGPoint(x: r.minX, y: r.maxY), 1.0, -1.0), (CGPoint(x: r.maxX, y: r.maxY), -1.0, -1.0)] {
            path.move(to: CGPoint(x: corner.x, y: corner.y + dy * length))
            path.addLine(to: CGPoint(x: corner.x, y: corner.y + dy * radius))
            path.addQuadCurve(to: CGPoint(x: corner.x + dx * radius, y: corner.y), control: corner)
            path.addLine(to: CGPoint(x: corner.x + dx * length, y: corner.y))
        }
        return path
    }
}

/// Where to find the code, past setup, and a paste for no camera.
private struct ScanNote: View {
    @ObservedObject var pairing: PairingModel

    var body: some View {
        VStack(spacing: 14) {
            Text(Brand.strong(
                AttributedString(localized: "Past setup? On your computer, click **File** in the menu bar, then **Connect a Device\u{2026}**"),
                size: 15, relativeTo: .subheadline
            ))
                .font(Brand.font(15, relativeTo: .subheadline))
                .foregroundStyle(Brand.textSecondary)
            if pairing.saved == nil {
                // Uses the code without showing it: it holds the pairing secret.
                PasteButton(payloadType: String.self) { strings in
                    if let code = strings.first { Task { @MainActor in await pairing.handle(code: code) } }
                }
                .buttonBorderShape(.capsule)
                .tint(Brand.buttonFace)
                .foregroundStyle(Brand.text)
                .disabled(pairing.isBusy)
            }
        }
    }
}

/// The check code, a digit to a tile.
private struct CodeArt: View {
    let code: String
    let compact: Bool
    @State private var shown = false

    var body: some View {
        HStack(spacing: compact ? 10 : 14) {
            ForEach(Array(code.enumerated()), id: \.offset) { index, digit in
                Text(String(digit))
                    .font(Brand.font(compact ? 44 : 56, weight: 700, relativeTo: .largeTitle))
                    .foregroundStyle(Brand.text)
                    .frame(width: compact ? 64 : 84, height: compact ? 84 : 108)
                    .background(Brand.surfaceRaised, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                    .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(Brand.border))
                    .shadow(color: Color.black.opacity(0.35).opacity(0.5), radius: 12, y: 6)
                    .opacity(shown ? 1 : 0)
                    .offset(y: shown ? 0 : 14)
                    .animation(.smooth(duration: 0.45).delay(0.15 + 0.07 * Double(index)), value: shown)
            }
        }
        .onAppear { shown = true }
        .accessibilityElement()
        .accessibilityLabel("Code: \(code.map(String.init).joined(separator: " "))")
    }
}

private struct ConnectedChip: View {
    let hostName: String

    var body: some View {
        Label {
            Text("Connected to \(hostName)")
        } icon: {
            Image(systemName: "checkmark.circle.fill")
                .symbolRenderingMode(.palette)
                .foregroundStyle(Brand.onAccent, Brand.accent)
        }
            .font(Brand.font(15, weight: 500, relativeTo: .subheadline))
            .foregroundStyle(Brand.text)
            .padding(.vertical, 8)
            .padding(.horizontal, 14)
            .background(Brand.surfaceRaised, in: Capsule())
            .overlay(Capsule().strokeBorder(Brand.border))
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
