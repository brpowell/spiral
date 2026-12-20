import AVFoundation
import SwiftUI
import XCTest
@testable import Spiral

@MainActor
final class WelcomeFlowTests: XCTestCase {
    private var defaults: UserDefaults!
    private let suite = "welcome-tests"

    override func setUp() {
        super.setUp()
        UserDefaults().removePersistentDomain(forName: suite)
        defaults = UserDefaults(suiteName: suite)
    }

    override func tearDown() {
        UserDefaults().removePersistentDomain(forName: suite)
        super.tearDown()
    }

    private func flow(arguments: [String] = [], isPaired: Bool = false) -> WelcomeFlow {
        WelcomeFlow(defaults: defaults, arguments: arguments, isPaired: isPaired)
    }

    func testShowsOnFirstLaunchUntilFinished() {
        let first = flow()
        XCTAssertTrue(first.isPresented)
        XCTAssertEqual(first.step, .intro)
        XCTAssertFalse(first.canGoBack)
        first.finish()
        XCTAssertFalse(first.isPresented)
        XCTAssertFalse(flow().isPresented)
    }

    func testAnInstallPairedBeforeTheWelcomeSkipsIt() {
        XCTAssertFalse(flow(isPaired: true).isPresented)
        XCTAssertFalse(flow().isPresented)
    }

    func testTheLaunchArgumentShowsItAgain() {
        flow().finish()
        let again = flow(arguments: [WelcomeFlow.showArgument], isPaired: true)
        XCTAssertTrue(again.isPresented)
    }

    func testResetStartsOverAndRestartsTheViews() {
        let welcome = flow()
        welcome.answer(hasDesktop: true)
        welcome.finish()
        let run = welcome.run
        welcome.reset()
        XCTAssertTrue(welcome.isPresented)
        XCTAssertEqual(welcome.history, [.intro])
        XCTAssertEqual(welcome.run, run + 1)
        XCTAssertTrue(flow().isPresented, "Not finished, so the next launch shows it too")
    }

    func testWithTheDesktopAppItGoesStraightToScanning() {
        let welcome = flow()
        welcome.answer(hasDesktop: true)
        XCTAssertEqual(welcome.step, .scan)
        XCTAssertTrue(welcome.canGoBack)
        welcome.back()
        XCTAssertEqual(welcome.step, .intro)
    }

    func testWithoutItGetDesktopComesFirst() {
        let welcome = flow()
        welcome.answer(hasDesktop: false)
        XCTAssertEqual(welcome.step, .getDesktop)
        welcome.readyToScan()
        XCTAssertEqual(welcome.history, [.intro, .getDesktop, .scan])
        welcome.back()
        XCTAssertEqual(welcome.step, .getDesktop)
    }

    func testVerifyingHasNoBackAndAFailureReturnsToScanning() {
        let welcome = flow()
        welcome.answer(hasDesktop: true)
        welcome.confirming()
        XCTAssertEqual(welcome.step, .verify)
        XCTAssertFalse(welcome.canGoBack)
        welcome.back()
        XCTAssertEqual(welcome.step, .verify)
        welcome.confirmFailed()
        XCTAssertEqual(welcome.step, .scan)
    }

    func testPairingEndsAtReadyWithNoWayBack() {
        let welcome = flow()
        welcome.answer(hasDesktop: true)
        welcome.confirming()
        welcome.paired()
        XCTAssertEqual(welcome.history, [.ready])
        XCTAssertFalse(welcome.canGoBack)
    }

    func testStepsOnlyMoveFromWhereTheyBelong() {
        let welcome = flow()
        welcome.paired()
        welcome.confirming()
        welcome.readyToScan()
        XCTAssertEqual(welcome.step, .intro)
        welcome.answer(hasDesktop: false)
        welcome.answer(hasDesktop: true)
        XCTAssertEqual(welcome.step, .getDesktop)
    }
}

@MainActor
final class LogoRevealTests: XCTestCase {
    func testStartsCentredAndLandsOnTheLockup() {
        let start = RevealChoreography.pose(at: 0)
        XCTAssertEqual(start.x, RevealChoreography.startX)
        XCTAssertEqual(start.rotation, 0)
        XCTAssertEqual(start.word, 0)

        let end = RevealChoreography.pose(at: RevealChoreography.end)
        XCTAssertEqual(end.x, 0, accuracy: 1e-9)
        // Half a turn: the glyph looks the same as at rest.
        XCTAssertEqual(end.rotation, 180, accuracy: 1e-9)
        XCTAssertEqual(end.scale, 1, accuracy: 1e-9)
        XCTAssertEqual(end.spread, 0, accuracy: 1e-9)
        XCTAssertEqual(end.word, 1, accuracy: 1e-9)
        XCTAssertEqual(end.hopA, 0)
        XCTAssertEqual(end.rotationA.truncatingRemainder(dividingBy: 360), 0, accuracy: 1e-9)
    }

    func testMatchesTheDesktopsTiming() {
        // 8.3 beats at 150 bpm.
        XCTAssertEqual(RevealChoreography.end, 8.3, accuracy: 1e-9)
        XCTAssertEqual(RevealChoreography.duration, 3.32, accuracy: 1e-9)
    }

    func testPlayerCallsEachCueOnceThenFinishes() {
        let player = RevealPlayer()
        var cues: [RevealChoreography.Cue] = []
        var finished = 0
        player.onCue = { cues.append($0) }
        player.onFinish = { finished += 1 }
        player.advance(to: 1)
        player.advance(to: 2.6)
        player.advance(to: 100)
        player.advance(to: 200)
        XCTAssertEqual(cues, [.click, .chime(0), .chime(1), .chime(2), .chime(3), .swish, .toss])
        XCTAssertEqual(finished, 1)
        XCTAssertEqual(player.beat, RevealChoreography.end)
        XCTAssertTrue(player.isFinished)
    }

    func testFinishNowLandsWithoutCuesForReducedMotion() {
        let player = RevealPlayer()
        var cueCount = 0
        player.onCue = { _ in cueCount += 1 }
        player.finishNow()
        XCTAssertTrue(player.isFinished)
        XCTAssertEqual(player.beat, RevealChoreography.end)
        XCTAssertEqual(cueCount, 0)
    }

    func testTheMarksPathsParse() {
        let glyph = SpiralMark.noteABody.boundingRect.union(SpiralMark.noteBBody.boundingRect)
        XCTAssertEqual(glyph.midX, SpiralMark.center.x, accuracy: 20)
        XCTAssertEqual(glyph.midY, SpiralMark.center.y, accuracy: 20)
        let word = SpiralMark.wordmark.boundingRect.offsetBy(
            dx: SpiralMark.wordOffset.width, dy: SpiralMark.wordOffset.height)
        XCTAssertEqual(word.maxX, SpiralMark.wordRight, accuracy: 1)
        XCTAssertTrue(SpiralMark.lockupFrame.contains(word))
    }

    func testTheAppShipsTheJingleAndItCoversTheReveal() throws {
        let url = try XCTUnwrap(Bundle(for: AppModel.self).url(forResource: "RevealJingle", withExtension: "m4a"))
        let player = try AVAudioPlayer(contentsOf: url)
        // Beat 0 to the landing, then the ring and reverb.
        XCTAssertGreaterThan(player.duration, RevealChoreography.duration)
        XCTAssertLessThan(player.duration, 10)
    }
}

/// The launch screen draws the reveal's first frame; these keep the app's
/// side of the hand-over in step with it.
@MainActor
final class LaunchScreenTests: XCTestCase {
    private var bundle: Bundle { Bundle(for: AppModel.self) }

    func testTheBackButtonSitsWhereANavigationBarPutsItsOwn() {
        let phone = WelcomeMetrics(size: CGSize(width: 402, height: 778), safeArea: EdgeInsets())
        let pad = WelcomeMetrics(size: CGSize(width: 1180, height: 796), safeArea: EdgeInsets(), isPad: true)
        XCTAssertEqual(phone.backButtonInset, 16)
        XCTAssertEqual(pad.backButtonInset, 10)
        XCTAssertLessThan(pad.backButtonInset, pad.horizontalPadding, "Out in the margin, not in line with the page")
        XCTAssertEqual(phone.headerLogo.1.y, WelcomeMetrics.barControlsCenter, "Level with the back button")
    }

    func testTheAppIsAlwaysDarkLikeSprigDark() {
        XCTAssertEqual(bundle.object(forInfoDictionaryKey: "UIUserInterfaceStyle") as? String, "Dark")
    }

    func testTheLaunchScreenUsesTheGlyphAndBackground() throws {
        let screen = try XCTUnwrap(bundle.object(forInfoDictionaryKey: "UILaunchScreen") as? [String: Any])
        let image = try XCTUnwrap(screen["UIImageName"] as? String)
        let color = try XCTUnwrap(screen["UIColorName"] as? String)
        XCTAssertNotNil(UIImage(named: image, in: bundle, compatibleWith: nil))
        XCTAssertNotNil(UIColor(named: color, in: bundle, compatibleWith: nil))
    }

    func testABackSwipeGoesBackWhenFarEnoughOrFlung() {
        XCTAssertFalse(WelcomeView.swipeGoesBack(translation: 40, predicted: 60), "A nudge settles back")
        XCTAssertTrue(WelcomeView.swipeGoesBack(translation: 120, predicted: 130), "Far enough")
        XCTAssertTrue(WelcomeView.swipeGoesBack(translation: 50, predicted: 300), "A flick")
    }

    func testARippleSpreadsAndFadesAfterATurn() {
        XCTAssertNil(IntroOrbits.ripple(at: -0.1), "Not before it sets off")
        XCTAssertNil(IntroOrbits.ripple(at: IntroOrbits.ringLife + 0.1), "Gone once spread")
        let early = IntroOrbits.ripple(at: 0.3)!, late = IntroOrbits.ripple(at: 2.5)!
        XCTAssertLessThan(early.0, late.0, "It grows outward")
        XCTAssertGreaterThan(early.1, late.1, "And fades as it goes")
        XCTAssertEqual(IntroOrbits.ripple(at: IntroOrbits.ringLife)!.1, 0, accuracy: 1e-9)
        XCTAssertGreaterThan(IntroOrbits.ripple(at: IntroOrbits.ringLife / 2)!.1, 0.5, "It lingers before fading")
        let times = IntroOrbits.ringTimes
        XCTAssertEqual(times.count, 8)
        XCTAssertEqual(times.first! + times.last!, IntroOrbits.spin.duration, accuracy: 0.01,
                       "Spread evenly either side of halfway")
        XCTAssertLessThan(times.last!, IntroOrbits.spin.duration, "Every ring sets off while it turns")
        let gaps = zip(times, times.dropFirst()).map { $1 - $0 }
        XCTAssertGreaterThan(gaps.min()!, 0.06, "Rings come a beat apart, not all at once")
        XCTAssertGreaterThan(gaps.first!, 2 * gaps[gaps.count / 2], "Sparse at the start, dense at full speed")
        XCTAssertGreaterThan(times.first!, IntroOrbits.spin.duration * 0.25, "None while it eases off")
    }

    func testTheIntroLogoHasTheLaunchImageSizes() {
        let phone = WelcomeMetrics(size: CGSize(width: 402, height: 778), safeArea: EdgeInsets())
        XCTAssertEqual(phone.heroGlyphHeight, (phone.artSide * 0.65).rounded(), "The brandmark carries most of the art size")
        XCTAssertGreaterThan(phone.heroLift, 0, "The last step rises a little above the shared line")
        XCTAssertLessThanOrEqual(phone.scanSide, phone.artSide, "The scanner never outgrows the art")
        XCTAssertLessThanOrEqual(phone.scanSide, 238, "The scanner sits a little under the full art size")
        // The last step's slot is the brandmark's own height, not the lockup's,
        // so its gap to the title matches the other steps.
        XCTAssertLessThan(phone.heroGlyphHeight, phone.heroLogo.0 / SpiralMark.lockupAspect)
        XCTAssertEqual(phone.heroGlyphHeight / (phone.heroLogo.0 / SpiralMark.lockupAspect),
                       SpiralMark.glyphBounds.height / SpiralMark.lockupFrame.height, accuracy: 1e-9)
        let pad = WelcomeMetrics(size: CGSize(width: 820, height: 1160), safeArea: EdgeInsets(), isPad: true)
        // scripts/make-launch-image.swift renders at these widths.
        XCTAssertEqual(phone.introLogoWidth, 280)
        // The intro stacks the lockup, then the blurb, then the question card,
        // with the lockup above the middle of the screen.
        for metrics in [phone, pad] {
            XCTAssertLessThan(metrics.introLogo.1.y, metrics.screenCenter.y)
            XCTAssertGreaterThan(metrics.introBlurbTop, metrics.introLogo.1.y)
            XCTAssertGreaterThan(metrics.introCardTop, metrics.introBlurbTop)
        }
        XCTAssertEqual(pad.introLogoWidth, 480)
    }

    func testTheIntroLogoSitsMidScreenNotMidSafeArea() {
        let insets = EdgeInsets(top: 62, leading: 0, bottom: 34, trailing: 0)
        let metrics = WelcomeMetrics(size: CGSize(width: 402, height: 874 - 62 - 34), safeArea: insets)
        XCTAssertEqual(metrics.screenCenter, CGPoint(x: 201, y: 437))
    }
}

final class BrandTests: XCTestCase {
    func testTheThemeFontsRegister() {
        Theme.registerFonts(in: Bundle(for: AppModel.self))
        XCTAssertNotNil(UIFont(name: "Rubik-Light", size: 17), "Sprig Dark's font, Rubik")
        XCTAssertNotNil(UIFont(name: "Inter-Regular", size: 17))
        XCTAssertNotNil(UIFont(name: "Outfit-Thin", size: 17))
        for name in ["RoundedMplus1c-Medium", "RoundedMplus1c-Bold", "RoundedMplus1c-ExtraBold"] {
            XCTAssertNotNil(UIFont(name: name, size: 17), name)
        }
    }

    func testThemeFontsTakeTextStyleSizesAndFollowDynamicType() {
        Theme.registerFonts(in: Bundle(for: AppModel.self))
        let theme = Theme.builtIn
        let standard = UITraitCollection(preferredContentSizeCategory: .large)
        for style: UIFont.TextStyle in [.body, .headline, .footnote, .caption1] {
            let sf = UIFont.preferredFont(forTextStyle: style, compatibleWith: standard)
            let font = theme.uiFont(style, size: .large)
            XCTAssertEqual(font.pointSize, sf.pointSize, accuracy: 0.01, "\(style.rawValue)")
            XCTAssertTrue(font.familyName.hasPrefix("Rubik"), "Sprig Dark's typeface")
            XCTAssertGreaterThan(theme.uiFont(style, size: .accessibility3).pointSize, sf.pointSize * 1.5)
            XCTAssertLessThan(theme.uiFont(style, size: .xSmall).pointSize, sf.pointSize)
        }
    }
}

final class RevealHapticsTests: XCTestCase {
    @MainActor func testEveryCueHasAValidPattern() throws {
        XCTAssertEqual(RevealHaptics.allCues.count, RevealChoreography.cues.count)
        for cue in RevealHaptics.allCues {
            let pattern = try RevealHaptics.pattern(for: cue)
            XCTAssertGreaterThan(pattern.duration, 0, "\(cue)")
            // Each cue's buzz is over before the next could come.
            XCTAssertLessThan(pattern.duration, 0.6, "\(cue)")
        }
    }
}

final class StandUpTests: XCTestCase {
    func testStartsAndEndsAtRest() {
        XCTAssertEqual(StandUpChoreography.pose(at: 0), .rest)
        let end = StandUpChoreography.pose(at: StandUpChoreography.end)
        for value in [end.x, end.y, end.swayA, end.hopA, end.rotationA, end.swayB, end.hopB, end.rotationB] {
            XCTAssertEqual(value, 0, accuracy: 1e-6)
        }
        XCTAssertEqual(end.scale, 1, accuracy: 1e-9)
    }

    func testBothNotesStandUprightBeforeTheJumps() {
        let pose = StandUpChoreography.pose(at: StandUpChoreography.hopsFrom - 0.2)
        XCTAssertEqual(pose.rotationA, 360 + StandUpChoreography.standA, accuracy: 1e-6)
        XCTAssertEqual(pose.rotationB, StandUpChoreography.standB, accuracy: 1e-6)
        XCTAssertEqual(pose.scale, StandUpChoreography.standingScale, accuracy: 1e-9)
    }

    func testJumpsLeftLeaningBackThenRightLeaningForward() {
        let h = StandUpChoreography.hopsFrom, jump = StandUpChoreography.jump
        let left = StandUpChoreography.pose(at: h + 0.75)
        XCTAssertEqual(left.swayB, -jump, accuracy: 1e-6)
        XCTAssertLessThan(left.rotationB, StandUpChoreography.standB)
        let right = StandUpChoreography.pose(at: h + 2.25)
        XCTAssertEqual(right.swayB, jump, accuracy: 1e-6)
        XCTAssertGreaterThan(right.rotationB, StandUpChoreography.standB)
    }

    func testLastsSevenAndAHalfBeats() {
        XCTAssertEqual(StandUpChoreography.end, 7.4, accuracy: 1e-9)
        XCTAssertEqual(StandUpChoreography.duration, 2.96, accuracy: 1e-9)
    }
}

final class WelcomeHeadingTests: XCTestCase {
    /// The heading's first line sits at the optical centre, and the graphic's
    /// slot ends one graphic gap above it.
    func testHeadingSitsAtTheOpticalCentre() {
        let inset = EdgeInsets(top: 62, leading: 0, bottom: 34, trailing: 0)
        let phone = WelcomeMetrics(size: CGSize(width: 402, height: 778), safeArea: inset)
        XCTAssertEqual(phone.headingCenter, 874 * 0.44, accuracy: 1e-9)
        let headingTop = 62 + WelcomeMetrics.barHeight + phone.artHeight + phone.graphicGap
        XCTAssertEqual(headingTop, phone.headingCenter - 18, accuracy: 1e-9)
        XCTAssertLessThanOrEqual(phone.artSide, phone.artHeight)

        let pad = WelcomeMetrics(size: CGSize(width: 834, height: 1166),
                                 safeArea: EdgeInsets(top: 24, leading: 0, bottom: 20, trailing: 0), isPad: true)
        XCTAssertEqual(pad.headingCenter, 1210 * 0.45, accuracy: 1e-9)
        XCTAssertEqual(pad.artSide, 360, "A tall iPad keeps the full-size art")
    }

    func testSmallPhonesShrinkTheGraphicToKeepTheHeadingInPlace() {
        let se = WelcomeMetrics(size: CGSize(width: 375, height: 647),
                                safeArea: EdgeInsets(top: 20, leading: 0, bottom: 0, trailing: 0))
        XCTAssertLessThan(se.artSide, 280)
        XCTAssertGreaterThan(se.artSide, 120)
    }
}
