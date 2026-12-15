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
    /// How far an edge swipe back has pulled the page.
    @State private var backPull: CGFloat = 0
    /// Bumped to start the scanner afresh after a failed code.
    @State private var scanAttempt = 0

    /// How long the glyph sits still before the reveal plays.
    static let startDelay: Duration = .seconds(1)
    /// How long the finished lockup holds before it moves.
    static let hold: Duration = .milliseconds(800)
    /// The desktop's dock curve, cubic-bezier(0.22, 1, 0.36, 1).
    static let dock = Animation.timingCurve(0.22, 1, 0.36, 1, duration: 0.8)
    /// Moving between steps: a quick, snappy spring (it also carries the
    /// lockup between the hero and the header).
    static let pageChange = Animation.spring(response: 0.34, dampingFraction: 0.84)
    /// A step crossfades with a pop: the old one snaps out, the new one fades
    /// up fast from a touch smaller, with a nudge in the direction of travel.
    static func stepTransition(forward: Bool) -> AnyTransition {
        .asymmetric(
            insertion: .opacity.animation(.easeOut(duration: 0.2).delay(0.05))
                .combined(with: .scale(scale: 0.97))
                .combined(with: .offset(x: forward ? 12 : -12)),
            removal: .opacity.animation(.easeIn(duration: 0.1))
                .combined(with: .scale(scale: 1.02))
                .combined(with: .offset(x: forward ? -12 : 12))
        )
    }
    static let introBlurb: LocalizedStringKey = "Seamlessly manage and listen to your own music from your devices."

    var body: some View {
        GeometryReader { geometry in
            let metrics = WelcomeMetrics(
                size: geometry.size, safeArea: geometry.safeAreaInsets,
                isPad: UIDevice.current.userInterfaceIdiom == .pad
            )
            ZStack(alignment: .topLeading) {
                WelcomeBackground()
                if revealed && flow.step == .intro {
                    IntroHero(metrics: metrics, blurb: Self.introBlurb)
                        .transition(.asymmetric(
                            insertion: .opacity.animation(.easeOut(duration: 0.2).delay(0.05)),
                            removal: .opacity.animation(.easeIn(duration: 0.1))
                        ))
                }
                if revealed {
                    page(metrics)
                        .transition(.opacity.combined(with: .offset(y: 16)))
                }
                logo(metrics)
            }
            .ignoresSafeArea()
            .simultaneousGesture(backSwipe)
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
            : flow.step == .intro ? metrics.introLogo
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
                .transition(Self.stepTransition(forward: forward))
                // Only the step follows a back swipe; the header stays put.
                .offset(x: backPull)
                .opacity(1 - Double(min(backPull / 400, 0.4)))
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
                        .backButtonSurface()
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Back")
                .transition(.opacity)
            }
            Spacer()
        }
    }

    @ViewBuilder private func step(_ metrics: WelcomeMetrics) -> some View {
        switch flow.step {
        case .intro:
            IntroQuestion(metrics: metrics, title: "Have you downloaded Spiral for your computer yet?") {
                BrandButton("Yes", kind: .primary) { navigate { flow.answer(hasDesktop: true) } }
                    .accessibilityIdentifier("welcomeYes")
                BrandButton("Not yet", kind: .secondary) { navigate { flow.answer(hasDesktop: false) } }
                    .accessibilityIdentifier("welcomeNotYet")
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
                    BrandButton("Okay, I\u{2019}m there", kind: .primary) { navigate { flow.readyToScan() } }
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
                        BrandButton("Continue", kind: .primary) { navigate { flow.paired() } }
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
                    BrandButton("Browse your library", kind: .primary, action: onFinish)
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

    // MARK: Back swipe

    /// How close to the left edge a back swipe has to start, like a
    /// navigation stack's.
    static let backSwipeEdge: CGFloat = 28

    /// Whether a swipe from the edge, let go here, goes back: far enough, or
    /// flung.
    static func swipeGoesBack(translation: CGFloat, predicted: CGFloat) -> Bool {
        translation > 90 || predicted > 220
    }

    /// A swipe in from the left edge goes back, as in a navigation stack: the
    /// page follows the finger, then pops back a step or settles in place.
    private var backSwipe: some Gesture {
        DragGesture(minimumDistance: 12)
            .onChanged { value in
                guard flow.canGoBack, value.startLocation.x < Self.backSwipeEdge,
                      abs(value.translation.width) > abs(value.translation.height) else { return }
                // Follows the finger, a little behind it.
                backPull = max(0, value.translation.width) * 0.6
            }
            .onEnded { value in
                guard flow.canGoBack, value.startLocation.x < Self.backSwipeEdge else { return }
                if Self.swipeGoesBack(translation: value.translation.width,
                                      predicted: value.predictedEndTranslation.width) {
                    UIImpactFeedbackGenerator(style: .light).impactOccurred()
                    navigate(forward: false) {
                        flow.back()
                        backPull = 0
                    }
                } else {
                    withAnimation(.spring(response: 0.3, dampingFraction: 0.8)) { backPull = 0 }
                }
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
    /// Art on the left, text and actions on the right.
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
            ? CGPoint(x: left + artWidth / 2, y: top + artHeight / 2)
            : CGPoint(x: left + contentWidth / 2, y: top + artHeight / 2)
    }
    /// The side of a square that sits well in the art area.
    var artSide: CGFloat { min(artWidth, artHeight - 24, isCompact ? 280 : 360) }

    /// The lockup on the intro: high, with the blurb under it and the orbits
    /// around it; on the left when split.
    var introLogo: (CGFloat, CGPoint) {
        if isSplit {
            let top = safeArea.top + Self.barHeight
            return (min(400, artWidth * 0.75), CGPoint(x: artCenter.x, y: top + (size.height - Self.barHeight) * 0.42))
        }
        return (introLogoSize,
                CGPoint(x: safeArea.leading + size.width / 2,
                        y: safeArea.top + size.height * (isCompact ? 0.30 : 0.40)))
    }
    private var introLogoSize: CGFloat { isCompact ? min(250, contentWidth * 0.78) : 380 }

    /// Where the intro's blurb starts, under the lockup.
    var introBlurbTop: CGFloat { blurbTop(underLogoAt: introLogo.1.y) }
    /// Where the intro's card would like to start, set a little lower than
    /// the hero's own spacing would put it (as if the lockup sat at
    /// `cardAnchor`), so the hero gets room above and the card stays close
    /// under it. It gives way to the bottom of the screen when short of room.
    var introCardTop: CGFloat {
        let cardAnchor = safeArea.top + size.height * (isCompact ? 0.335 : 0.44)
        // Allowing the blurb two lines, then a gap.
        return blurbTop(underLogoAt: cardAnchor) + (isCompact ? 50 : 58) + (isCompact ? 40 : 56)
    }
    private func blurbTop(underLogoAt y: CGFloat) -> CGFloat {
        y + introLogoSize / SpiralMark.lockupAspect / 2 + (isCompact ? 26 : 34)
    }

    /// The lockup as the art, on the last step.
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
                art.frame(width: metrics.artWidth, height: metrics.artHeight)
                VStack(alignment: .leading, spacing: 32) {
                    Spacer(minLength: 0)
                    text(alignment: .leading)
                    actions
                    Spacer(minLength: 0)
                }
                .frame(width: metrics.splitTextWidth)
            }
        } else {
            VStack(spacing: 0) {
                art.frame(width: metrics.contentWidth, height: metrics.artHeight)
                // Scrolls only when the text can't fit (large Dynamic Type): a
                // scroll view holds touches back while it decides whether one is
                // a scroll, which made the buttons in it slow to press.
                ViewThatFits(in: .vertical) {
                    column
                    ScrollView { column }
                        .scrollBounceBehavior(.basedOnSize)
                }
                .frame(maxHeight: .infinity, alignment: .top)
                if metrics.isCompact {
                    actions
                        .padding(.vertical, 16)
                }
            }
        }
    }

    /// The stacked layout's text, with the buttons following it on iPad; on
    /// iPhone they sit at the bottom instead, in reach of a thumb.
    private var column: some View {
        VStack(spacing: 32) {
            text(alignment: .center)
            if !metrics.isCompact { actions }
        }
        .frame(maxWidth: 520)
        .frame(maxWidth: .infinity)
        .padding(.top, metrics.isCompact ? 8 : 24)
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

/// The welcome's page, which the launch splash shares so the two meet
/// seamlessly: the desktop's page fill, the surface in the top corner easing
/// into the page. The launch screen can only draw the plain page, so the fill
/// eases in over it while the glyph sits still, before anything moves.
struct WelcomeBackground: View {
    @State private var filled = false

    var body: some View {
        ZStack {
            Brand.background
            Rectangle()
                .fill(Brand.pageFill)
                .opacity(filled ? 1 : 0)
        }
        .onAppear {
            withAnimation(.easeOut(duration: 0.6)) { filled = true }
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
                Text(verbatim: "spiralpowered.com")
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
                    BrandButton("Scan again", action: retry)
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
            Brand.strong(
                AttributedString(localized: "Past setup? On your computer, click **File** in the menu bar, then **Connect a Device\u{2026}**"),
                size: 15, relativeTo: .subheadline
            )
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

// MARK: - Intro

/// The intro's hero, drawn around the lockup (which the welcome positions
/// itself): the website's pulsing rings, a soft glow, and the blurb as the
/// lockup's tagline. In screen coordinates, like the lockup.
struct IntroHero: View {
    let metrics: WelcomeMetrics
    let blurb: LocalizedStringKey

    var body: some View {
        let (width, center) = metrics.introLogo
        let blurbWidth: CGFloat = metrics.isCompact ? min(320, metrics.contentWidth) : 420
        let blurbTop = metrics.introBlurbTop
        ZStack(alignment: .topLeading) {
            IntroOrbits(logoWidth: width, compact: metrics.isCompact, isPad: metrics.isPad)
                .position(center)
            Text(blurb)
                .font(Brand.font(metrics.isCompact ? 17 : 20, relativeTo: .body))
                .lineSpacing(3)
                .multilineTextAlignment(.center)
                .foregroundStyle(Brand.textSecondary)
                .frame(width: blurbWidth, height: 160, alignment: .top)
                .position(x: center.x, y: blurbTop + 80)
        }
        .allowsHitTesting(false)
    }
}

/// The website hero's rings around the lockup (spiral-powered,
/// `LandingPage/Hero/hero.css`): eight accent rings, each swelling outward and
/// fading over 8 s, started 0.85 s apart so they ripple out from the centre.
/// Above the lockup sit the devices your music reaches, a phone, the computer
/// and a tablet, with the one you're holding lit up.
struct IntroOrbits: View {
    let logoWidth: CGFloat
    let compact: Bool
    var isPad = false

    enum Device: CaseIterable {
        case phone, computer, tablet

        var symbol: String {
            switch self {
            case .phone: "iphone"
            case .computer: "laptopcomputer"
            case .tablet: "ipad.landscape"
            }
        }

        /// Where it sits on its arc, in degrees (0 is right, 270 straight up).
        var angle: Double {
            switch self {
            case .phone: 215
            case .computer: 270
            case .tablet: 325
            }
        }
    }

    /// The device the app is running on.
    static func current(isPad: Bool) -> Device { isPad ? .tablet : .phone }

    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var start = Date.now
    @State private var shown = false
    @State private var floating = false

    /// The site's ring diameters, in rem (16 pt), scaled down for the screen.
    private static let diameters: [CGFloat] = [9, 16, 25, 36, 50, 66, 84, 104]
    private var remScale: CGFloat { compact ? 16 * 0.62 : 16 * 0.85 }
    private static let period: TimeInterval = 8
    private static let stagger: TimeInterval = 0.85
    /// `ring-pulse`: (progress, opacity, scale).
    private static let keyframes: [(Double, Double, Double)] = [
        (0, 0, 0.92), (0.0625, 0.45, 0.98), (0.25, 0.36, 1.076), (0.4375, 0.26, 1.148),
        (0.625, 0.16, 1.196), (0.8125, 0.07, 1.22), (1, 0, 1.244),
    ]

    var body: some View {
        let side = (Self.diameters.last ?? 0) * remScale * 1.25
        ZStack {
            RadialGradient(colors: [Brand.accent.opacity(0.13), .clear],
                           center: .center, startRadius: 0, endRadius: logoWidth * 0.9)
                .frame(width: logoWidth * 1.8, height: logoWidth * 1.8)
            TimelineView(.animation(paused: reduceMotion)) { context in
                Canvas { canvas, size in
                    let center = CGPoint(x: size.width / 2, y: size.height / 2)
                    let elapsed = context.date.timeIntervalSince(start)
                    for (index, diameter) in Self.diameters.enumerated() {
                        let (opacity, scale) = reduceMotion
                            ? (0.18, 1.0)
                            : Self.pulse(at: elapsed - Self.stagger * Double(index))
                        guard opacity > 0 else { continue }
                        let radius = diameter * remScale / 2 * scale
                        let ring = Path(ellipseIn: CGRect(x: center.x - radius, y: center.y - radius,
                                                          width: radius * 2, height: radius * 2))
                        // The site's border: the accent at 42%.
                        canvas.stroke(ring, with: .color(Brand.accent.opacity(0.42 * opacity)), lineWidth: 1.5)
                    }
                }
            }
            .frame(width: side, height: side)
            devices(radius: 0.62 * logoWidth)
        }
        .frame(width: side, height: side)
        .onAppear {
            start = .now
            shown = true
            guard !reduceMotion else { return }
            withAnimation(.easeInOut(duration: 3.2).repeatForever(autoreverses: true)) { floating = true }
        }
    }

    private func devices(radius: CGFloat) -> some View {
        let current = Self.current(isPad: isPad)
        return ZStack {
            ForEach(Array(Device.allCases.enumerated()), id: \.offset) { index, device in
                let radians = device.angle * .pi / 180
                bubble(device, lit: device == current)
                    .offset(x: cos(radians) * radius, y: sin(radians) * radius)
                    .offset(y: floating ? (index == 1 ? -3 : 3) : 0)
                    .scaleEffect(shown ? 1 : 0.6)
                    .opacity(shown ? 1 : 0)
                    .animation(.spring(response: 0.5, dampingFraction: 0.7).delay(0.35 + 0.1 * Double(index)),
                               value: shown)
            }
        }
    }

    private func bubble(_ device: Device, lit: Bool) -> some View {
        // The same size as the others; only its colour sets it apart.
        let side: CGFloat = compact ? 40 : 48
        return Image(systemName: device.symbol)
            .font(.system(size: side * 0.42, weight: .medium))
            .foregroundStyle(lit ? Brand.accent.opacity(0.9) : Brand.textSecondary)
            .frame(width: side, height: side)
            .background(lit ? Brand.accent.opacity(0.09) : Brand.surfaceRaised, in: Circle())
            .overlay(Circle().strokeBorder(lit ? Brand.accent.opacity(0.32) : Brand.border))
            .background(Circle().fill(Brand.background).padding(-4))
            // A faint glow, just enough to catch the eye.
            .shadow(color: lit ? Brand.accent.opacity(0.18) : .clear, radius: 8)
            .accessibilityHidden(true)
    }

    /// A ring's opacity and scale `time` seconds into its loop; hidden before
    /// its first start, like the site's delayed animation.
    static func pulse(at time: TimeInterval) -> (Double, Double) {
        guard time >= 0 else { return (0, 1) }
        let progress = time.truncatingRemainder(dividingBy: period) / period
        for (from, to) in zip(keyframes, keyframes.dropFirst()) where progress <= to.0 {
            let t = (progress - from.0) / (to.0 - from.0)
            return (from.1 + (to.1 - from.1) * t, from.2 + (to.2 - from.2) * t)
        }
        return (0, keyframes.last!.2)
    }
}

/// The intro's question and its answers, on a raised card: at the bottom, in
/// reach of a thumb, or on the right when split. The buttons stack full width,
/// so each is a big target.
struct IntroQuestion<Actions: View>: View {
    let metrics: WelcomeMetrics
    let title: LocalizedStringKey
    @ViewBuilder let actions: Actions

    var body: some View {
        let compact = metrics.isCompact
        let size: CGFloat = compact ? 24 : 28
        let shape = RoundedRectangle(cornerRadius: compact ? 26 : 30, style: .continuous)
        let card = VStack(spacing: compact ? 20 : 26) {
            Text(title)
                .font(Brand.font(size, weight: 700, relativeTo: .title2))
                .tracking(-0.015 * size)
                .multilineTextAlignment(.center)
                .foregroundStyle(Brand.text)
                .fixedSize(horizontal: false, vertical: true)
            VStack(spacing: 12) { actions }
        }
        .padding(.horizontal, compact ? 18 : 28)
        .padding(.top, compact ? 24 : 32)
        .padding(.bottom, compact ? 18 : 28)
        .background {
            shape.fill(Brand.surface)
            shape.fill(LinearGradient(colors: [.white.opacity(0.04), .clear], startPoint: .top, endPoint: .center))
        }
        .overlay(shape.strokeBorder(Brand.border))
        .shadow(color: .black.opacity(0.35), radius: 30, y: 10)
        .frame(maxWidth: metrics.isSplit ? metrics.splitTextWidth : 480)

        if metrics.isSplit {
            card.frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .trailing)
        } else {
            // Up to the card's spot under the hero, giving way when short of room.
            let gap = metrics.introCardTop - metrics.safeArea.top - WelcomeMetrics.barHeight
            VStack(spacing: 0) {
                Color.clear.frame(maxHeight: max(0, gap))
                card
                Spacer(minLength: compact ? 4 : 40)
            }
            .frame(maxWidth: .infinity)
        }
    }
}

private extension View {
    /// The welcome's back button: Liquid Glass, which lenses the page behind
    /// and responds to touch.
    func backButtonSurface() -> some View {
        contentShape(Circle())
            .glassEffect(.regular.interactive(), in: Circle())
    }
}
