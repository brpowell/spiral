import SwiftUI
import UIKit

/// The first-run welcome, over the app: plays the logo reveal, then walks
/// through pairing with the computer. The lockup stays on screen throughout:
/// the hero on the intro and the last step, small in the header between.
struct WelcomeView: View {
    @Environment(\.theme) private var theme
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
    /// When the brandmark's Stand-up dance started on the last step; nil when
    /// it isn't playing.
    @State private var standStart: Date?
    /// Bumped by a tap on the brandmark to play the dance again.
    @State private var standEncores = 0
    /// The brandmark's turns on the intro, in degrees, and when each began
    /// (each sends a ripple out through the rings).
    @State private var introSpin = 0.0
    @State private var spinTimes: [Date] = []

    /// How long the glyph sits still before the reveal plays.
    static let startDelay: Duration = .seconds(1)
    /// How long the finished lockup holds before it moves.
    static let hold: Duration = .milliseconds(800)
    /// How long the brandmark rests on the intro before its first turn, and
    /// between turns.
    static let firstSpin: Duration = .seconds(0.8)
    static let spinEvery: Duration = .seconds(8)
    /// Two full turns, easing in and out (see `IntroOrbits.spin`).
    static let spinCurve = Animation.timingCurve(
        IntroOrbits.spin.x1, IntroOrbits.spin.y1, IntroOrbits.spin.x2, IntroOrbits.spin.y2,
        duration: IntroOrbits.spin.duration)
    /// How long the brandmark rests on the last step before it dances.
    static let standDelay: Duration = .milliseconds(700)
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
                    IntroHero(metrics: metrics, blurb: Self.introBlurb, spins: spinTimes)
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
        let ready = revealed && flow.step == .ready
        let target = !revealed ? (metrics.introLogoWidth, metrics.screenCenter)
            : flow.step == .intro ? metrics.introLogo
            : Self.isHero(flow.step) ? metrics.heroLogo : metrics.headerLogo
        // The glyph leads: the logo scales about the glyph and is placed by
        // where the glyph should be, so it glides in a straight line between
        // spots while the word comes and goes beside it. On the last step the
        // glyph alone sits in the middle.
        let glyph = CGFloat(-RevealChoreography.startX) * width / SpiralMark.lockupFrame.width
        let scale = target.0 / width
        let glyphAt = ready ? target.1 : CGPoint(x: target.1.x + glyph * scale, y: target.1.y)
        let anchor = UnitPoint(x: 0.5 + glyph / width, y: 0.5)
        // On the last step only the brandmark comes down, in the middle, and
        // once it has landed it dances.
        return TimelineView(.animation(paused: standStart == nil)) { timeline in
            LogoRevealView(player: player, markOnly: ready ? 1 : 0, standBeat: standBeat(at: timeline.date),
                           spin: introSpin)
        }
        .frame(width: width, height: height)
        // A tap on the brandmark, once it's still, plays the dance again.
        .overlay {
            if ready && !reduceMotion {
                Color.clear
                    .frame(width: height * 1.6, height: height * 1.6)
                    .contentShape(Circle())
                    .offset(x: glyph)
                    .onTapGesture { if standStart == nil { standEncores += 1 } }
                    #if DEBUG
                    // Debug builds: a long press replays the move here from scanning.
                    .onLongPressGesture { replayArrival() }
                    #endif
            }
        }
        .scaleEffect(scale, anchor: anchor)
        .position(x: glyphAt.x - glyph, y: glyphAt.y)
        .allowsHitTesting(ready)
        .task(id: ready ? standEncores : -1) { await playStandUp(again: standEncores > 0) }
        .task(id: revealed && flow.step == .intro) { await spinOnIntro() }
    }

    /// Turns the brandmark every so often while the intro is up, each turn
    /// sending a ripple out through the rings.
    private func spinOnIntro() async {
        guard revealed, flow.step == .intro, !reduceMotion else { return }
        var wait = Self.firstSpin
        while true {
            try? await Task.sleep(for: wait)
            guard !Task.isCancelled else { return }
            spinTimes = spinTimes.suffix(2) + [.now]
            withAnimation(Self.spinCurve) { introSpin += IntroOrbits.spin.degrees }
            wait = Self.spinEvery
        }
    }

    /// The dance's beat at `date`, or nil when it isn't playing.
    private func standBeat(at date: Date) -> Double? {
        guard let standStart else { return nil }
        let beat = date.timeIntervalSince(standStart) / RevealChoreography.secondsPerBeat
        return min(max(0, beat), StandUpChoreography.end)
    }

    /// Plays Stand-up once, after the mark has landed on the last step, and
    /// again straight away on a tap.
    private func playStandUp(again: Bool) async {
        standStart = nil
        guard revealed, flow.step == .ready, !reduceMotion else {
            standEncores = 0
            return
        }
        if !again { try? await Task.sleep(for: Self.standDelay) }
        guard !Task.isCancelled else { return }
        standStart = .now
        try? await Task.sleep(for: .seconds(StandUpChoreography.duration))
        guard !Task.isCancelled else { return }
        standStart = nil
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
            topBar(metrics)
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

    private func topBar(_ metrics: WelcomeMetrics) -> some View {
        HStack {
            if flow.canGoBack {
                Button {
                    navigate(forward: false) { flow.back() }
                } label: {
                    Image(systemName: "chevron.left")
                        .font(.system(size: 17, weight: .semibold))
                        .foregroundStyle(theme.text)
                        .frame(width: 44, height: 44)
                        .backButtonSurface()
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Back")
                // Out of the page's margin to where a navigation bar puts its
                // back button.
                .offset(x: metrics.backButtonInset - metrics.horizontalPadding,
                        y: WelcomeMetrics.barControlsCenter - WelcomeMetrics.barHeight / 2)
                .transition(.opacity)
            }
            Spacer()
        }
    }

    @ViewBuilder private func step(_ metrics: WelcomeMetrics) -> some View {
        switch flow.step {
        case .intro:
            IntroQuestion(metrics: metrics, title: "Do you have the desktop app?") {
                BrandButton("Yes", kind: .primary) { navigate { flow.answer(hasDesktop: true) } }
                    .accessibilityIdentifier("welcomeYes")
            } secondary: {
                BrandButton("Not yet", kind: .secondary) { navigate { flow.answer(hasDesktop: false) } }
                    .accessibilityIdentifier("welcomeNotYet")
            }
        case .getDesktop:
            WelcomeStepPage(
                metrics: metrics,
                title: "Get the desktop app",
                message: "Download it free from [spiralpowered.com](https://spiralpowered.com/downloads), then follow setup to \u{201C}Connect your device\u{201D}."
            ) {
                DesktopArt(side: metrics.artSide, scale: metrics.isCompact ? 0.9 : 1.06)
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
                title: "Pair your computer",
                message: "Scan the QR code in the desktop app to link your library to this device."
            ) {
                ScanArt(pairing: pairing, attempt: scanAttempt, side: metrics.scanSide) {
                    pairing.clearFailure()
                    scanAttempt += 1
                }
            } note: {
                ScanNote(metrics: metrics)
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
                    ProgressView().tint(theme.textSecondary)
                    Text("Waiting for your computer\u{2026}")
                }
                .font(theme.font(15, relativeTo: .subheadline))
                .foregroundStyle(theme.textSecondary)
            } actions: {
                EmptyView()
            }
        case .ready:
            WelcomeStepPage(
                metrics: metrics,
                title: "You\u{2019}re all set",
                message: "Stream your library at home, and download what you want to take on the go.",
                lift: metrics.heroLift
            ) {
                // Holds the brandmark's place, at its own height so the gap to
                // the title matches the other steps; the mark itself is drawn
                // over the whole welcome, at `heroLogo`.
                Color.clear
                    .frame(height: metrics.isSplit ? nil : metrics.heroGlyphHeight)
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

    #if DEBUG
    /// Debug only: back to scanning, then on to the last step again, as when
    /// pairing finishes.
    private func replayArrival() {
        navigate(forward: false) { flow.replayFromScan() }
        Task {
            try? await Task.sleep(for: .seconds(1.2))
            navigate { flow.paired() }
        }
    }
    #endif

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
    /// How far under the status bar a navigation bar centres its controls
    /// (measured on iOS 26), a little above the middle of the header.
    static let barControlsCenter: CGFloat = 22
    static let splitGap: CGFloat = 64

    /// iPhone-sized, or an iPad app in a narrow split.
    var isCompact: Bool { size.width < 600 }
    /// Art on the left, text and actions on the right.
    var isSplit: Bool { size.width >= 900 && size.width > size.height }
    var horizontalPadding: CGFloat { isCompact ? 24 : 56 }
    /// A navigation bar's back button inset from the screen's edge, measured
    /// on iOS 26: closer to the edge on iPad than on iPhone.
    var backButtonInset: CGFloat { isPad ? 10 : 16 }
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

    /// Stacked, every step's heading sits at the same height: its first
    /// line's middle at the screen's optical centre, a little above the
    /// middle, so reading starts where the eye rests. The graphic takes the
    /// room above it; the message and buttons follow below.
    var headingCenter: CGFloat {
        (safeArea.top + size.height + safeArea.bottom) * (isCompact ? 0.44 : 0.45)
    }
    /// Half the heading's first line, from its top to its middle.
    private var headingHalfLine: CGFloat { isCompact ? 18 : 22 }

    var artHeight: CGFloat {
        if isSplit { return size.height - Self.barHeight }
        let headingTop = headingCenter - headingHalfLine
        return max(0, headingTop - graphicGap - safeArea.top - Self.barHeight)
    }
    var splitTextWidth: CGFloat { min(440, contentWidth * 0.45) }
    /// When split, the art gets a column as wide as the text's, and the two
    /// sit centred together, so neither half outweighs the other.
    var artWidth: CGFloat { isSplit ? splitTextWidth : contentWidth }
    /// Where the split pair starts, centring it on the screen.
    private var splitLeft: CGFloat {
        safeArea.leading + horizontalPadding + (contentWidth - (artWidth + Self.splitGap + splitTextWidth)) / 2
    }
    var artCenter: CGPoint {
        let top = safeArea.top + Self.barHeight
        return isSplit
            ? CGPoint(x: splitLeft + artWidth / 2, y: top + artHeight / 2)
            : CGPoint(x: safeArea.leading + horizontalPadding + contentWidth / 2, y: top + artHeight / 2)
    }
    /// The intro's hero keeps the whole width beside its card.
    private var introArtWidth: CGFloat { isSplit ? contentWidth - splitTextWidth - Self.splitGap : contentWidth }
    /// Between a step's graphic and its heading when stacked.
    var graphicGap: CGFloat { isCompact ? 36 : 48 }
    /// The side of a square that sits well in the art area.
    var artSide: CGFloat { min(artWidth, artHeight - 20, isCompact ? 280 : 360) }
    /// The scanner, a little under the full art size where there's room: at
    /// full size its solid bezel outweighs the lighter art on the other steps.
    var scanSide: CGFloat { min(artSide, ((isCompact ? 280 : 360) * 0.85).rounded()) }

    /// The lockup on the intro: high, with the blurb under it and the orbits
    /// around it; on the left when split.
    var introLogo: (CGFloat, CGPoint) {
        if isSplit {
            let top = safeArea.top + Self.barHeight
            let x = safeArea.leading + horizontalPadding + introArtWidth / 2
            return (min(400, introArtWidth * 0.75), CGPoint(x: x, y: top + (size.height - Self.barHeight) * 0.42))
        }
        return (introLogoSize,
                CGPoint(x: safeArea.leading + size.width / 2,
                        y: safeArea.top + size.height * (isCompact ? 0.26 : 0.31)))
    }
    private var introLogoSize: CGFloat { isCompact ? min(250, contentWidth * 0.78) : 380 }

    /// Where the intro's blurb starts, under the lockup.
    var introBlurbTop: CGFloat { blurbTop(underLogoAt: introLogo.1.y) }
    /// Where the intro's card would like to start, set a little lower than
    /// the hero's own spacing would put it (as if the lockup sat at
    /// `cardAnchor`), so the hero gets room above and the card stays close
    /// under it. It gives way to the bottom of the screen when short of room.
    var introCardTop: CGFloat {
        let cardAnchor = safeArea.top + size.height * (isCompact ? 0.295 : 0.35)
        // Allowing the blurb two lines, then a gap.
        return blurbTop(underLogoAt: cardAnchor) + (isCompact ? 50 : 58) + (isCompact ? 40 : 56)
    }
    private func blurbTop(underLogoAt y: CGFloat) -> CGFloat {
        y + introLogoSize / SpiralMark.lockupAspect / 2 + (isCompact ? 26 : 34)
    }

    /// The lockup as the art, on the last step.
    var heroLogo: (CGFloat, CGPoint) {
        let width = heroLogoWidth
        guard !isSplit else { return (width, artCenter) }
        // On the art area's floor when stacked, like every step's graphic:
        // just above the heading, lifted with it.
        let floor = safeArea.top + Self.barHeight + artHeight - heroLift
        return (width, CGPoint(x: artCenter.x, y: floor - heroGlyphHeight / 2))
    }

    /// The glyph's share of the lockup's frame height.
    private static let glyphShare = SpiralMark.glyphBounds.height / SpiralMark.lockupFrame.height

    /// The lockup's width that gives the brandmark its height on the last step.
    private var heroLogoWidth: CGFloat {
        isSplit ? min(440, artWidth * 0.9) : heroGlyphHeight / Self.glyphShare * SpiralMark.lockupAspect
    }

    /// How tall the brandmark stands on the last step: stacked, most of the
    /// art size, so it carries about the weight of the other steps' graphics.
    var heroGlyphHeight: CGFloat {
        isSplit ? heroLogoWidth / SpiralMark.lockupAspect * Self.glyphShare : (artSide * 0.65).rounded()
    }

    /// How far the last step's heading sits above the others': its
    /// connected chip makes it heavier below, so it rises a little to match.
    var heroLift: CGFloat { isSplit ? 0 : (isCompact ? 16 : 24) }
    /// The lockup in the header, between.
    var headerLogo: (CGFloat, CGPoint) {
        (isCompact ? 104 : 120,
         CGPoint(x: safeArea.leading + size.width / 2, y: safeArea.top + Self.barControlsCenter))
    }
}

/// One step: art and text, stacked or side by side, actions at the bottom.
struct WelcomeStepPage<Art: View, Note: View, Actions: View>: View {
    @Environment(\.theme) private var theme
    let metrics: WelcomeMetrics
    var lead: LocalizedStringKey?
    let title: LocalizedStringKey
    var message: LocalizedStringKey?
    /// Raises the heading (and all with it) above the shared line.
    var lift: CGFloat = 0
    @ViewBuilder let art: Art
    @ViewBuilder var note: Note
    @ViewBuilder var actions: Actions

    init(
        metrics: WelcomeMetrics, lead: LocalizedStringKey? = nil,
        title: LocalizedStringKey, message: LocalizedStringKey? = nil, lift: CGFloat = 0,
        @ViewBuilder art: () -> Art, @ViewBuilder note: () -> Note,
        @ViewBuilder actions: () -> Actions
    ) {
        self.metrics = metrics
        self.lead = lead
        self.title = title
        self.message = message
        self.lift = lift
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
            .frame(maxWidth: .infinity)
        } else {
            VStack(spacing: 0) {
                VStack(spacing: 0) {
                    // Every graphic sits just above the heading, the same gap
                    // under each, and the heading at the same height on every
                    // step (see `WelcomeMetrics.headingCenter`).
                    art
                        .frame(width: metrics.contentWidth, height: max(0, metrics.artHeight - lift), alignment: .bottom)
                    // Scrolls only when the text can't fit (large Dynamic Type): a
                    // scroll view holds touches back while it decides whether one is
                    // a scroll, which made the buttons in it slow to press.
                    ViewThatFits(in: .vertical) {
                        column
                        ScrollView { column }
                            .scrollBounceBehavior(.basedOnSize)
                    }
                    .frame(maxHeight: .infinity, alignment: .top)
                }
            }
        }
    }

    /// The stacked layout's text, with the buttons following it, the same gap
    /// down as the text is from the graphic.
    private var column: some View {
        VStack(spacing: metrics.graphicGap) {
            text(alignment: .center)
            actions
        }
        .frame(maxWidth: 520)
        .frame(maxWidth: .infinity)
        .padding(.top, metrics.graphicGap)
    }

    private func text(alignment: HorizontalAlignment) -> some View {
        let textAlignment: TextAlignment = alignment == .center ? .center : .leading
        return VStack(alignment: alignment, spacing: 14) {
            if let lead {
                Text(lead)
                    .font(theme.font(metrics.isCompact ? 18 : 20, relativeTo: .body))
                    .foregroundStyle(theme.textSecondary)
                    .padding(.bottom, 6)
            }
            Text(title)
                .font(theme.font(metrics.isCompact ? 30 : 36, weight: 700, relativeTo: .title1))
                .tracking(-0.02 * (metrics.isCompact ? 30 : 36))
                .foregroundStyle(theme.text)
            if let message {
                Text(message)
                    .font(theme.font(metrics.isCompact ? 17 : 18, relativeTo: .body))
                    .lineSpacing(4)
                    .foregroundStyle(theme.textSecondary)
                    .tint(theme.accent)
            }
            // Stacked, a note sits as far below the message as the message's
            // heading is from the graphic, like the buttons.
            note
                .padding(.top, metrics.isSplit ? 6 : metrics.graphicGap - 14)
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
    @Environment(\.theme) private var theme
    @State private var filled = false

    var body: some View {
        ZStack {
            theme.background
            Rectangle()
                .fill(theme.pageFill)
                .opacity(filled ? 1 : 0)
        }
        .onAppear {
            withAnimation(.easeOut(duration: 0.6)) { filled = true }
        }
    }
}

// MARK: - Art

/// A computer with a download button on its screen: get the desktop app.
/// On a loop the button is pressed, its ring fills as if the app were
/// downloading, and the screen fills with the brand mark from the button out.
private struct DesktopArt: View {
    @Environment(\.theme) private var theme
    static let downloads = URL(string: "https://spiralpowered.com/downloads")!

    let side: CGFloat
    /// The laptop's width against `side`.
    var scale: CGFloat = 1.06
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    /// One moment of the loop.
    struct Beat {
        var press: CGFloat = 0
        var scale: CGFloat = 1
        var progress: CGFloat = 0
        var ring: CGFloat = 0
        /// The button leaving for the brand screen.
        var away: CGFloat = 0
        /// How far the brand fill has spread from the button.
        var reveal: CGFloat = 0
        var screen: CGFloat = 1
        var mark: CGFloat = 0
    }

    /// A still frame for Reduce Motion: partway through a download.
    static let still = Beat(progress: 0.65, ring: 1)

    static let screenColor = Color(rgb: 0x121409)

    var body: some View {
        // As tall as the laptop, so it sits on the art area's floor; the glow
        // round it takes no room.
        ZStack {
            if reduceMotion {
                laptop(Self.still)
            } else {
                KeyframeAnimator(initialValue: Beat(), repeating: true) { beat in
                    laptop(beat)
                } keyframes: { _ in
                    // A calm loop of 10 s: a long rest before the click, a
                    // steady download, and a long look at the mark.
                    KeyframeTrack(\.press) {
                        LinearKeyframe(0, duration: 1.2)
                        CubicKeyframe(1, duration: 0.14)
                        SpringKeyframe(0, duration: 0.45, spring: .bouncy(duration: 0.35, extraBounce: 0.15))
                        LinearKeyframe(0, duration: 8.21)
                    }
                    KeyframeTrack(\.scale) {
                        LinearKeyframe(1, duration: 1.2)
                        CubicKeyframe(0.96, duration: 0.14)
                        SpringKeyframe(1, duration: 0.45, spring: .bouncy(duration: 0.4, extraBounce: 0.2))
                        LinearKeyframe(1, duration: 8.21)
                    }
                    KeyframeTrack(\.ring) {
                        LinearKeyframe(0, duration: 1.4)
                        CubicKeyframe(1, duration: 0.3)
                        LinearKeyframe(1, duration: 6.7)
                        LinearKeyframe(0, duration: 0.02)
                        LinearKeyframe(0, duration: 1.58)
                    }
                    KeyframeTrack(\.progress) {
                        LinearKeyframe(0, duration: 1.6)
                        CubicKeyframe(0.35, duration: 0.8)
                        CubicKeyframe(0.62, duration: 0.7)
                        CubicKeyframe(1, duration: 0.9)
                        LinearKeyframe(1, duration: 4.4)
                        LinearKeyframe(0, duration: 0.02)
                        LinearKeyframe(0, duration: 1.58)
                    }
                    // As the ring closes, the button gives way to the mark.
                    KeyframeTrack(\.away) {
                        LinearKeyframe(0, duration: 3.9)
                        CubicKeyframe(1, duration: 0.45)
                        LinearKeyframe(1, duration: 4.05)
                        SpringKeyframe(0, duration: 0.5, spring: .smooth(duration: 0.45))
                        LinearKeyframe(0, duration: 1.1)
                    }
                    KeyframeTrack(\.reveal) {
                        LinearKeyframe(0, duration: 3.9)
                        CubicKeyframe(1, duration: 0.85)
                        LinearKeyframe(1, duration: 3.65)
                        LinearKeyframe(0, duration: 0.02)
                        LinearKeyframe(0, duration: 1.58)
                    }
                    // Back on only once the fill has shrunk away, or the two
                    // overlap for a frame and the brand flashes.
                    KeyframeTrack(\.screen) {
                        LinearKeyframe(1, duration: 7.9)
                        CubicKeyframe(0, duration: 0.5)
                        LinearKeyframe(0, duration: 0.2)
                        LinearKeyframe(1, duration: 0.01)
                        LinearKeyframe(1, duration: 1.39)
                    }
                    KeyframeTrack(\.mark) {
                        LinearKeyframe(0, duration: 4.15)
                        SpringKeyframe(1, duration: 0.7, spring: .bouncy(duration: 0.6, extraBounce: 0.1))
                        LinearKeyframe(1, duration: 3.05)
                        CubicKeyframe(0, duration: 0.5)
                        LinearKeyframe(0, duration: 1.6)
                    }
                }
            }
        }
        .frame(width: side * scale * 1.22)
        .background {
            Circle()
                .fill(RadialGradient(
                    colors: [theme.accent.opacity(0.12), .clear],
                    center: .center, startRadius: 0, endRadius: side * 0.5
                ))
                .frame(width: side, height: side)
                .allowsHitTesting(false)
        }
        .accessibilityHidden(true)
    }

    private func laptop(_ beat: Beat) -> some View {
        let width = side * scale
        let height = width * 0.64
        let line = max(2, side * 0.01)
        let lidRadius = width * 0.055
        let lid = RoundedRectangle(cornerRadius: lidRadius, style: .continuous)
        // A black-glass bezel round the display, a little deeper at the top
        // for the camera.
        let bezel = width * 0.032
        let topBezel = bezel * 1.5
        let displayWidth = width - bezel * 2
        let displayHeight = height - bezel - topBezel
        let display = RoundedRectangle(cornerRadius: max(2, lidRadius - bezel), style: .continuous)
        let reach = hypot(displayWidth, displayHeight)
        let deck = max(line * 2.6, width * 0.04)
        return VStack(spacing: 0) {
            ZStack(alignment: .top) {
                lid.fill(Color(rgb: 0x0B0C07))
                Circle()
                    .fill(Color(rgb: 0x34362B))
                    .frame(width: max(2.5, bezel * 0.38))
                    .padding(.top, (topBezel - max(2.5, bezel * 0.38)) / 2)
                ZStack {
                    display.fill(Self.screenColor)
                    // The brand fill spreads from the button to the display's corners.
                    ZStack {
                        Color(rgb: 0x202C0C)
                        RadialGradient(colors: [theme.accent.opacity(0.22), .clear],
                                       center: .center, startRadius: 0, endRadius: displayWidth * 0.5)
                        SpiralGlyph.onTile
                            .frame(height: displayHeight * 0.5)
                            .scaleEffect(0.6 + beat.mark * 0.4)
                            .rotationEffect(.degrees(-24 * (1 - beat.mark)))
                            .opacity(beat.mark)
                    }
                    .mask {
                        Circle().frame(width: reach * beat.reveal, height: reach * beat.reveal)
                    }
                    .opacity(beat.screen)
                    // A faint sheen across the glass.
                    LinearGradient(colors: [.white.opacity(0.05), .clear],
                                   startPoint: .topLeading, endPoint: UnitPoint(x: 0.55, y: 0.6))
                    DownloadBadge(size: displayHeight * 0.36, beat: beat)
                        .scaleEffect(1 - beat.away * 0.3)
                        .opacity(1 - beat.away)
                }
                .frame(width: displayWidth, height: displayHeight)
                .clipShape(display)
                .padding(.top, topBezel)
            }
            .frame(width: width, height: height)
            .overlay(lid.inset(by: -line / 2).stroke(theme.text, lineWidth: line))
            // The base: a deck wider than the lid, with the notch for
            // opening it and a soft shadow under it.
            ZStack(alignment: .top) {
                UnevenRoundedRectangle(topLeadingRadius: deck * 0.2, bottomLeadingRadius: deck * 0.9,
                                       bottomTrailingRadius: deck * 0.9, topTrailingRadius: deck * 0.2,
                                       style: .continuous)
                    .fill(LinearGradient(colors: [theme.text, theme.textSecondary],
                                         startPoint: .top, endPoint: .bottom))
                UnevenRoundedRectangle(bottomLeadingRadius: deck * 0.35, bottomTrailingRadius: deck * 0.35,
                                       style: .continuous)
                    .fill(Color(rgb: 0xA49F8B))
                    .frame(width: width * 0.15, height: deck * 0.38)
            }
            .frame(width: width * 1.2, height: deck)
            .padding(.top, line * 0.5)
            .background(alignment: .bottom) {
                Ellipse()
                    .fill(Color.black.opacity(0.45))
                    .frame(width: width * 1.1, height: deck * 1.2)
                    .blur(radius: deck * 0.7)
                    .offset(y: deck * 0.7)
            }
        }
    }
}

/// The badge: a leaf-green button with depth, like the primary buttons, in a
/// ring that fills with the download.
private struct DownloadBadge: View {
    @Environment(\.theme) private var theme
    let size: CGFloat
    let beat: DesktopArt.Beat

    var body: some View {
        let depth = size * 0.06
        let ringWidth = max(2.5, size * 0.055)
        let gap = size * 0.09
        let ringSize = size + (gap + ringWidth) * 2
        ZStack {
            Circle()
                .stroke(theme.border, lineWidth: ringWidth)
                .frame(width: ringSize - ringWidth, height: ringSize - ringWidth)
                .opacity(beat.ring)
            Circle()
                .trim(from: 0, to: beat.progress)
                .stroke(theme.accent, style: StrokeStyle(lineWidth: ringWidth, lineCap: .round))
                .rotationEffect(.degrees(-90))
                .frame(width: ringSize - ringWidth, height: ringSize - ringWidth)
                // A round cap draws a dot even at zero, so it fades in.
                .opacity(beat.ring * min(1, beat.progress * 40))
                .shadow(color: theme.accent.opacity(0.35 * beat.progress), radius: 6)
            ZStack {
                Circle()
                    .fill(Color(rgb: 0x5A7A1C))
                    .offset(y: depth)
                face
                    .offset(y: beat.press * (depth - 1))
            }
            .frame(width: size, height: size)
            .scaleEffect(beat.scale)
        }
    }

    private var face: some View {
        ZStack {
            Circle().fill(theme.accent)
            Circle().fill(LinearGradient(
                colors: [.white.opacity(0.2 * (1 - beat.press * 0.7)), .clear],
                startPoint: .top, endPoint: .center
            ))
            Circle().fill(LinearGradient(
                colors: [.black.opacity(0.16 * beat.press), .clear],
                startPoint: .top, endPoint: .center
            ))
            Circle().strokeBorder(Color(rgb: 0x759C2A))
            Circle().strokeBorder(LinearGradient(
                colors: [.white.opacity(0.4 * (1 - beat.press * 0.75)), .clear],
                startPoint: .top, endPoint: .center
            ))
            Image(systemName: "arrow.down")
                .font(.system(size: size * 0.4, weight: .bold))
                .offset(y: beat.press * size * 0.03)
        }
        .foregroundStyle(theme.onAccent)
    }
}

/// The camera, set into a raised bezel. It covers itself
/// while the computer answers, and when a code fails.
private struct ScanArt: View {
    @Environment(\.theme) private var theme
    @ObservedObject var pairing: PairingModel
    let attempt: Int
    let side: CGFloat
    let retry: () -> Void

    /// Whether the camera light has come on, and the camera with it.
    @State private var live = false
    /// Why the camera can't scan, if it can't.
    @State private var problem: ScannerProblem?

    var body: some View {
        TactileBezel(side: side, warning: warning, corners: live && !covered,
                     onLive: { withAnimation(.easeOut(duration: 0.18)) { live = true } }) {
            window(side: $0)
        }
    }

    /// Whether a panel covers the camera, saying something.
    private var covered: Bool {
        if pairing.saved != nil, !pairing.isBusy { return true }
        if problem != nil { return true }
        switch pairing.phase {
        case .busy, .failed: return true
        default: return false
        }
    }

    /// Whether something's wrong: the scan failed, or the camera's unusable.
    private var warning: Bool {
        if pairing.saved != nil, !pairing.isBusy { return false }
        if problem != nil { return true }
        if case .failed = pairing.phase { return true }
        return false
    }

    /// The camera and anything covering it.
    private func window(side: CGFloat) -> some View {
        ZStack {
            if pairing.saved == nil {
                // Running from the start, so it's warm, but shown only once
                // the light is on.
                // Nothing gets through while a panel is up, such as a failed
                // scan's, until Scan again clears it.
                ScannerView(paused: covered, onProblem: { found in
                    withAnimation(.easeOut(duration: 0.2)) { problem = found }
                }) { code in
                    Task { await pairing.handle(code: code) }
                }
                .id(attempt)
                .opacity(live ? 1 : 0)
            }
            cover
        }
        .frame(width: side, height: side)
        .background(Color(rgb: 0x131A07))
        .clipShape(RoundedRectangle(cornerRadius: side * 0.08, style: .continuous))
    }

    @ViewBuilder private var cover: some View {
        if let saved = pairing.saved, !pairing.isBusy {
            coverPanel {
                Image(systemName: "checkmark.circle.fill")
                    .font(.system(size: 44))
                    .foregroundStyle(theme.accent)
                Text("Connected to \(saved.hostName)")
            }
        } else if let problem, !pairing.isBusy {
            coverPanel {
                warningIcon
                switch problem {
                case .accessDenied:
                    Text("Enable camera access for Spiral in Settings.")
                        .font(theme.font(15, relativeTo: .subheadline))
                    BrandButton("Open Settings", size: .small) {
                        if let url = URL(string: UIApplication.openSettingsURLString) {
                            UIApplication.shared.open(url)
                        }
                    }
                    .padding(.top, 4)
                case .noCamera:
                    Text("There\u{2019}s no camera on this device.")
                        .font(theme.font(15, relativeTo: .subheadline))
                }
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
                    warningIcon
                    Text(text)
                        .font(theme.font(15, relativeTo: .subheadline))
                    BrandButton("Scan again", size: .small, action: retry)
                        .padding(.top, 4)
                }
            default:
                EmptyView()
            }
        }
    }

    private var warningIcon: some View {
        Image(systemName: "exclamationmark.triangle.fill")
            .font(.system(size: 34))
            .foregroundStyle(theme.warning)
    }

    private func coverPanel(@ViewBuilder _ content: () -> some View) -> some View {
        VStack(spacing: 14) { content() }
            .font(theme.font(16, weight: 500, relativeTo: .body))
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

/// The scanner as a device: the camera set into a raised bezel with the
/// buttons' depth, small leaf-green corners inside, and a camera light.
private struct TactileBezel<Window: View>: View {
    @Environment(\.theme) private var theme
    let side: CGFloat
    /// Something went wrong: the light turns amber.
    var warning = false
    /// Whether the viewfinder corners show; not over a panel of text.
    var corners = true
    /// Called as the camera light comes on for good.
    var onLive: () -> Void = {}
    @ViewBuilder let window: (CGFloat) -> Window

    var body: some View {
        let bezel = max(12, side * 0.045)
        let depth: CGFloat = 6
        let outer = RoundedRectangle(cornerRadius: side * 0.08 + bezel, style: .continuous)
        let inner = side - bezel * 2
        ZStack {
            outer.fill(Color(rgb: 0x26281D)).offset(y: depth)
            ButtonFace(shape: outer)
            outer.fill(LinearGradient(colors: [.white.opacity(0.06), .clear], startPoint: .top, endPoint: .center))
            outer.strokeBorder(theme.surfaceRaised)
            outer.strokeBorder(LinearGradient(colors: [.white.opacity(0.22), .clear], startPoint: .top, endPoint: .center))
            ZStack {
                window(inner)
                // Fine and nearly square, in the accent darkened (the primary
                // button's edge), so they frame the camera without crowding it.
                // On the screen, not the bezel: they slide in from past the
                // window's corners as the camera goes live, and back out past
                // them when a panel covers it, cut off at the window's edge.
                ViewfinderCorners(inset: inner * (corners ? 0.07 : -0.12), length: inner * 0.11, radius: 3)
                    .stroke(Color(rgb: 0x759C2A), style: StrokeStyle(lineWidth: 2.5, lineCap: .butt))
                    .opacity(corners ? 1 : 0)
                    // Leaving waits a beat: a found code usually connects and
                    // moves on before then, so they go with the page whole
                    // rather than half way out.
                    .animation(corners ? .spring(response: 0.45, dampingFraction: 0.78)
                                       : .easeIn(duration: 0.22).delay(0.8),
                               value: corners)
                    .clipShape(RoundedRectangle(cornerRadius: inner * 0.08, style: .continuous))
                // Set into the bezel: shadowed along its top edge.
                RoundedRectangle(cornerRadius: inner * 0.08, style: .continuous)
                    .strokeBorder(LinearGradient(colors: [.black.opacity(0.55), .black.opacity(0.1)],
                                                 startPoint: .top, endPoint: .bottom), lineWidth: 2)
                    .allowsHitTesting(false)
            }
            .frame(width: inner, height: inner)
            CameraLight(size: max(6, bezel * 0.48), warning: warning, onLive: onLive)
                .frame(maxHeight: .infinity, alignment: .top)
                .padding(.top, (bezel - max(6, bezel * 0.48)) / 2)
        }
        .frame(width: side, height: side)
        // Its depth counts, so its bottom edge is what sits on the floor.
        .padding(.bottom, depth)
        .compositingGroup()
        .shadow(color: Color.black.opacity(0.35), radius: 22, y: 10)
    }
}

/// A small LED set into the bezel. It blinks twice as the step appears,
/// waits a moment, then stays on, green. On a warning it turns amber, flashes
/// a few times, then holds; green again once the warning clears.
private struct CameraLight: View {
    @Environment(\.theme) private var theme
    let size: CGFloat
    var warning = false
    var onLive: () -> Void = {}
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var on: CGFloat = 0
    @State private var powered = false

    /// The lit lens from its hot centre out, and the glow.
    private var lit: [Color] {
        warning
            ? [Color(rgb: 0xFFF6DC), Color(rgb: 0xF4D08A), theme.warning, Color(rgb: 0x8A6420)]
            : [Color(rgb: 0xF4FFD8), Color(rgb: 0xB8E85A), theme.accent, Color(rgb: 0x5A7A1C)]
    }
    private var glow: Color { warning ? theme.warning : theme.accent }

    var body: some View {
        ZStack {
            // The recess the LED sits in.
            Circle()
                .fill(Color(rgb: 0x1B1C15))
                .frame(width: size + 3, height: size + 3)
                .overlay(Circle().strokeBorder(LinearGradient(colors: [.black.opacity(0.6), .white.opacity(0.12)],
                                                              startPoint: .top, endPoint: .bottom), lineWidth: 1))
            // The lens: dark green when off, a hot centre fading to leaf when on.
            Circle()
                .fill(RadialGradient(colors: [Color(rgb: 0x2A3A12), Color(rgb: 0x18200B)],
                                     center: .init(x: 0.5, y: 0.4), startRadius: 0, endRadius: size * 0.6))
                .frame(width: size, height: size)
            Circle()
                .fill(RadialGradient(colors: lit, center: .center, startRadius: 0, endRadius: size * 0.55))
                .frame(width: size, height: size)
                .opacity(on)
            // A glint on the lens, lit or not.
            Ellipse()
                .fill(.white.opacity(0.55))
                .frame(width: size * 0.38, height: size * 0.24)
                .offset(x: -size * 0.14, y: -size * 0.2)
        }
        .frame(width: size + 3, height: size + 3)
        // The bloom and the light spilling onto the bezel, which take no
        // room, so the LED stays centred in the bezel.
        .overlay {
            ZStack {
                Ellipse()
                    .fill(RadialGradient(colors: [glow.opacity(0.28), .clear],
                                         center: .center, startRadius: 0, endRadius: size * 2.4))
                    .frame(width: size * 5, height: size * 2.6)
                Circle()
                    .fill(glow)
                    .frame(width: size, height: size)
                    .blur(radius: size * 0.6)
                    .opacity(0.9)
                Circle()
                    .fill(glow.opacity(0.5))
                    .frame(width: size * 2.2, height: size * 2.2)
                    .blur(radius: size * 1.1)
                    .opacity(0.6)
            }
            .opacity(on)
            .blendMode(.plusLighter)
        }
        .allowsHitTesting(false)
        .accessibilityHidden(true)
        .task(id: warning) {
            if !powered {
                // Already in trouble as it appears (sent back here from the
                // code check): no power-on blinks, straight to the warning.
                if !warning {
                    await power()
                    guard !Task.isCancelled else { return }
                } else {
                    onLive()
                }
                powered = true
            }
            if warning {
                await alarm()
            } else {
                withAnimation(.easeOut(duration: 0.18)) { on = 1 }
            }
        }
    }

    /// Six even flashes, then a steady amber.
    private func alarm() async {
        guard !reduceMotion else {
            on = 1
            return
        }
        withAnimation(.easeIn(duration: 0.05)) { on = 0 }
        try? await Task.sleep(for: .milliseconds(180))
        for _ in 0..<6 {
            guard !Task.isCancelled else { return }
            withAnimation(.easeOut(duration: 0.04)) { on = 1 }
            try? await Task.sleep(for: .milliseconds(240))
            guard !Task.isCancelled else { return }
            withAnimation(.easeIn(duration: 0.08)) { on = 0 }
            try? await Task.sleep(for: .milliseconds(240))
        }
        guard !Task.isCancelled else { return }
        withAnimation(.easeOut(duration: 0.18)) { on = 1 }
    }

    /// Blink, blink, a beat, on.
    private func power() async {
        guard !reduceMotion else {
            on = 1
            onLive()
            return
        }
        try? await Task.sleep(for: .milliseconds(450))
        for _ in 0..<2 {
            withAnimation(.easeOut(duration: 0.03)) { on = 1 }
            try? await Task.sleep(for: .milliseconds(70))
            withAnimation(.easeIn(duration: 0.05)) { on = 0 }
            try? await Task.sleep(for: .milliseconds(90))
        }
        try? await Task.sleep(for: .milliseconds(320))
        guard !Task.isCancelled else { return }
        withAnimation(.easeOut(duration: 0.18)) { on = 1 }
        onLive()
    }
}

/// Four rounded corner brackets, inset from the frame.
private struct ViewfinderCorners: Shape {
    var inset: CGFloat = 18
    var length: CGFloat?
    var radius: CGFloat = 14

    var animatableData: CGFloat {
        get { inset }
        set { inset = newValue }
    }

    func path(in rect: CGRect) -> Path {
        let length = length ?? min(rect.width, rect.height) * 0.14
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
    @Environment(\.theme) private var theme
    let metrics: WelcomeMetrics

    var body: some View {
        HelpTip {
            theme.strong(
                AttributedString(localized: "If you skipped this during desktop setup, click **File** in the menu bar, then **Connect a Device\u{2026}**"),
                size: 15, relativeTo: .subheadline
            )
        }
        // Beside the art, set a little further apart than other notes: an
        // aside, not more of the message.
        .padding(.top, metrics.isSplit ? 14 : 0)
    }
}

/// A tip, like the desktop's info alert: a tinted box with a bar down its
/// leading edge, an icon, and its text in the info colour.
struct HelpTip<Content: View>: View {
    @Environment(\.theme) private var theme
    @ViewBuilder let content: Content

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: 10, style: .continuous)
        HStack(alignment: .firstTextBaseline, spacing: 10) {
            Image(systemName: "info.circle.fill")
                .font(.system(size: 15, weight: .semibold))
                .accessibilityHidden(true)
            content
                .lineSpacing(2)
                .multilineTextAlignment(.leading)
                .frame(maxWidth: .infinity, alignment: .leading)
        }
        .foregroundStyle(theme.info)
        .padding(.vertical, 12)
        .padding(.leading, 16)
        .padding(.trailing, 14)
        .background(theme.infoBackground, in: shape)
        .overlay(alignment: .leading) {
            Rectangle().fill(theme.info).frame(width: 3)
        }
        .clipShape(shape)
        .overlay(shape.strokeBorder(theme.infoBorder))
        .accessibilityElement(children: .combine)
    }
}

/// The check code, a digit to a tile.
private struct CodeArt: View {
    @Environment(\.theme) private var theme
    let code: String
    let compact: Bool
    @State private var shown = false
    /// The last code shown. The pairing lets go of it the moment the
    /// computer answers, while this page is still fading out; it keeps
    /// showing it until it's gone.
    @State private var held = ""

    private var digits: String { code.isEmpty ? held : code }

    var body: some View {
        HStack(spacing: compact ? 10 : 14) {
            ForEach(Array(digits.enumerated()), id: \.offset) { index, digit in
                Text(String(digit))
                    .font(theme.font(compact ? 52 : 64, weight: 700, relativeTo: .largeTitle))
                    .foregroundStyle(theme.text)
                    .frame(width: compact ? 74 : 96, height: compact ? 98 : 124)
                    .background(theme.surfaceRaised, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                    .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(theme.border))
                    .shadow(color: Color.black.opacity(0.35).opacity(0.5), radius: 12, y: 6)
                    .opacity(shown ? 1 : 0)
                    .offset(y: shown ? 0 : 14)
                    .animation(.smooth(duration: 0.45).delay(0.15 + 0.07 * Double(index)), value: shown)
            }
        }
        .onAppear { shown = true }
        .onChange(of: code, initial: true) { _, code in
            if !code.isEmpty { held = code }
        }
        .accessibilityElement()
        .accessibilityLabel("Code: \(digits.map(String.init).joined(separator: " "))")
    }
}

private struct ConnectedChip: View {
    @Environment(\.theme) private var theme
    let hostName: String

    var body: some View {
        Label {
            Text("Connected to \(hostName)")
        } icon: {
            Image(systemName: "checkmark.circle.fill")
                .symbolRenderingMode(.palette)
                .foregroundStyle(theme.onAccent, theme.accent)
        }
            .font(theme.font(15, weight: 500, relativeTo: .subheadline))
            .foregroundStyle(theme.text)
            .padding(.vertical, 8)
            .padding(.horizontal, 14)
            .background(theme.surfaceRaised, in: Capsule())
            .overlay(Capsule().strokeBorder(theme.border))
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
    @Environment(\.theme) private var theme
    let metrics: WelcomeMetrics
    let blurb: LocalizedStringKey
    /// When the brandmark began each recent turn.
    var spins: [Date] = []

    var body: some View {
        let (width, center) = metrics.introLogo
        let blurbWidth: CGFloat = metrics.isCompact ? min(320, metrics.contentWidth) : 420
        let blurbTop = metrics.introBlurbTop
        ZStack(alignment: .topLeading) {
            IntroOrbits(logoWidth: width, compact: metrics.isCompact, spins: spins)
                .position(center)
            Text(blurb)
                .font(theme.font(metrics.isCompact ? 17 : 20, relativeTo: .body))
                .lineSpacing(3)
                .multilineTextAlignment(.center)
                .foregroundStyle(theme.textSecondary)
                .frame(width: blurbWidth, height: 160, alignment: .top)
                .position(x: center.x, y: blurbTop + 80)
        }
        .allowsHitTesting(false)
    }
}

/// Rings around the lockup, after the website hero's (spiral-powered,
/// `LandingPage/Hero/hero.css`). Each time the brandmark turns it sends a
/// ripple out: eight accent rings, coming faster as the spin speeds up,
/// swelling from the mark and fading as they go. With Reduce Motion they rest, faint and still.
struct IntroOrbits: View {
    @Environment(\.theme) private var theme
    let logoWidth: CGFloat
    let compact: Bool
    /// When the brandmark began each recent turn.
    var spins: [Date] = []

    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    /// The site's ring diameters, in rem (16 pt), scaled down for the screen.
    private static let diameters: [CGFloat] = [9, 16, 25, 36, 50, 66, 84, 104]
    private var remScale: CGFloat { compact ? 16 * 0.62 : 16 * 0.85 }
    /// The brandmark's spin: its timing curve's control points, length and
    /// angle (two full turns, so it flips over four times).
    static let spin = (x1: 0.65, y1: 0.0, x2: 0.35, y2: 1.0, duration: 3.0, degrees: 720.0)
    /// Rings per spin.
    static let ringCount = 8
    /// How long each ring travels.
    static let ringLife: TimeInterval = 7

    /// When, into the spin, each ring sets off. They follow the speed more than
    /// in step: spaced by the square of how fast the mark turns, so the slow
    /// start and end send none, and they come closer and closer together as it
    /// reaches full speed.
    static let ringTimes: [TimeInterval] = {
        func curve(_ a: Double, _ b: Double, _ t: Double) -> Double {
            let u = 1 - t
            return 3 * u * u * t * a + 3 * u * t * t * b + t * t * t
        }
        // Walk the timing curve, adding up speed² over time.
        let steps = 2000
        var times = [0.0], build = [0.0]
        var last = (time: 0.0, angle: 0.0)
        for step in 1...steps {
            let t = Double(step) / Double(steps)
            let now = (time: curve(spin.x1, spin.x2, t) * spin.duration, angle: curve(spin.y1, spin.y2, t))
            let elapsed = now.time - last.time
            let speed = elapsed > 0 ? (now.angle - last.angle) / elapsed : 0
            times.append(now.time)
            build.append(build[step - 1] + speed * speed * elapsed)
            last = now
        }
        let total = build[steps]
        return (0..<ringCount).map { ring in
            let target = (Double(ring) + 0.5) / Double(ringCount) * total
            return times[build.firstIndex { $0 >= target } ?? steps]
        }
    }()

    var body: some View {
        let side = (Self.diameters.last ?? 0) * remScale * 1.25
        // The glyph sits left of the lockup's middle: the ripple starts there.
        let glyphOffset = -CGFloat(RevealChoreography.startX) * logoWidth / SpiralMark.lockupFrame.width
        let glyphRadius = 377 * logoWidth / SpiralMark.lockupFrame.width
        let outer = (Self.diameters.last ?? 0) * remScale / 2
        ZStack {
            RadialGradient(colors: [theme.accent.opacity(0.13), .clear],
                           center: .center, startRadius: 0, endRadius: logoWidth * 0.9)
                .frame(width: logoWidth * 1.8, height: logoWidth * 1.8)
            TimelineView(.animation(paused: reduceMotion || spins.isEmpty)) { context in
                Canvas { canvas, size in
                    let mid = CGPoint(x: size.width / 2, y: size.height / 2)
                    func ring(_ center: CGPoint, _ radius: CGFloat, _ opacity: Double) {
                        let path = Path(ellipseIn: CGRect(x: center.x - radius, y: center.y - radius,
                                                          width: radius * 2, height: radius * 2))
                        // The site's border: the accent at 42%.
                        canvas.stroke(path, with: .color(theme.accent.opacity(0.42 * opacity)), lineWidth: 1.5)
                    }
                    if reduceMotion {
                        for diameter in Self.diameters { ring(mid, diameter * remScale / 2, 0.18) }
                        return
                    }
                    let origin = CGPoint(x: mid.x + glyphOffset, y: mid.y)
                    for spin in spins {
                        for (index, time) in Self.ringTimes.enumerated() {
                            let age = context.date.timeIntervalSince(spin) - time
                            guard let (grow, opacity) = Self.ripple(at: age) else { continue }
                            let fade = 1 - 0.06 * Double(index)
                            ring(origin, glyphRadius + (outer - glyphRadius) * grow, opacity * fade)
                        }
                    }
                }
            }
            .frame(width: side, height: side)
        }
        .frame(width: side, height: side)
        .accessibilityHidden(true)
    }

    /// A ring `age` seconds after it set off: how far it has grown (0 at the
    /// mark, 1 at the outermost ring) and its opacity; nil before or after.
    static func ripple(at age: TimeInterval) -> (Double, Double)? {
        guard age >= 0, age <= ringLife else { return nil }
        let t = age / ringLife
        // Slowing as it spreads, so it settles round the mark for a while.
        let grow = 1 - pow(1 - t, 2.2)
        // Up quickly, holding most of its strength, then fading late.
        let opacity = min(1, t / 0.04) * (1 - pow(t, 2.4))
        return (grow, opacity)
    }
}

/// The intro's question and its answers, on a raised card: at the bottom, in
/// reach of a thumb, or on the right when split. The answers sit side by side,
/// the main one on the right, and stack (main one on top) when their labels
/// can't fit, as at large text sizes.
struct IntroQuestion<Primary: View, Secondary: View>: View {
    @Environment(\.theme) private var theme
    let metrics: WelcomeMetrics
    let title: LocalizedStringKey
    @ViewBuilder let primary: Primary
    @ViewBuilder let secondary: Secondary

    var body: some View {
        let compact = metrics.isCompact
        let size: CGFloat = compact ? 24 : 28
        let shape = RoundedRectangle(cornerRadius: compact ? 26 : 30, style: .continuous)
        let card = VStack(spacing: compact ? 28 : 34) {
            Text(title)
                .font(theme.font(size, weight: 700, relativeTo: .title2))
                .tracking(-0.015 * size)
                .multilineTextAlignment(.center)
                .foregroundStyle(theme.text)
                .fixedSize(horizontal: false, vertical: true)
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 12) {
                    secondary
                    primary
                }
                VStack(spacing: 12) {
                    primary
                    secondary
                }
            }
        }
        .padding(.horizontal, compact ? 18 : 28)
        .padding(.top, compact ? 24 : 32)
        .padding(.bottom, compact ? 18 : 28)
        .background {
            shape.fill(theme.surface)
            shape.fill(LinearGradient(colors: [.white.opacity(0.04), .clear], startPoint: .top, endPoint: .center))
        }
        .overlay(shape.strokeBorder(theme.border))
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
