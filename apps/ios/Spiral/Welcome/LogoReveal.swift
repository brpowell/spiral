import Observation
import QuartzCore
import SwiftUI
import UIKit

/// The desktop app's logo reveal (`LogoReveal` in the motion bundle), ported
/// beat for beat: the two notes pop apart, bob on the chime beats, spin, wind
/// up and toss into place while the lockup slides left and the wordmark slides
/// out from under the glyph. Times are in beats at 150 bpm.
enum RevealChoreography {
    static let bpm: Double = 150
    static let secondsPerBeat = 60 / bpm

    // The bundle's locked-in timing (only what the reveal uses).
    static let windAmount: Double = 55
    static let windLength: Double = 0.9
    static let windCoil: Double = 0.07
    static let bobHeight: Double = 48
    static let bobFloat: Double = 0.95
    static let bobRock: Double = 10
    static let spinDelay: Double = 0.5
    static let spinStart: Double = 6.6
    static let spinLength: Double = 1.2
    static let slideOffset: Double = -0.1
    static let slideLength: Double = 1.2
    static let wordDelay: Double = -0.2
    static let wordLength: Double = 1.3
    static let wordTuck: Double = -44
    static let popAt: Double = 0.82
    static let popLength: Double = 0.55
    static let popSize: Double = 0.4

    static let spinFrom = spinStart + spinDelay
    static let spinTo = spinFrom + spinLength
    static let slideFrom = spinFrom + slideOffset
    static let slideTo = slideFrom + slideLength
    static let wordFrom = slideFrom + wordDelay
    static let wordTo = wordFrom + wordLength
    /// The beat the reveal lands on the lockup.
    static let end = max(spinTo, slideTo, wordTo)
    static var duration: TimeInterval { end * secondsPerBeat }

    /// The glyph starts centred in the lockup's frame and ends in its place.
    static let startX = Double(SpiralMark.lockupFrame.midX - SpiralMark.center.x)

    /// Moments the desktop marks with a sound.
    enum Cue: Equatable {
        /// The notes pop apart.
        case click
        /// A chime on a bob: 0 to 3, up the chord.
        case chime(Int)
        /// The notes spin together.
        case swish
        /// The wind-up and toss into place.
        case toss
    }

    static let cues: [(beat: Double, cue: Cue)] = [
        (popAt, .click),
        (2.0, .chime(0)), (2.5, .chime(1)), (3.0, .chime(2)), (3.5, .chime(3)),
        (4.0 + spinDelay, .swish),
        (spinFrom, .toss),
    ]

    struct Pose: Equatable {
        /// Rotation of the whole glyph, in degrees.
        var rotation: Double
        var scale: Double
        /// How far the notes sit from the centre, along their axis.
        var spread: Double
        var hopA: Double
        var hopB: Double
        var rotationA: Double
        var rotationB: Double
        /// The glyph's slide, in glyph space.
        var x: Double
        /// How far the wordmark has slid out, 0 to 1.
        var word: Double
    }

    static func pose(at beat: Double) -> Pose {
        let b = max(0, beat)
        // The dance's clock: from the spins on it runs `spinDelay` late.
        let t = min(b, 8 + spinDelay)
        let u = t < 4 ? t : max(4, t - spinDelay)
        let scale = track(u, [(0, 1, .io3), (0.8, 0.88, .ioS), (1.3, 0.8, .oBack), (1.6, 0.76, .ioS),
                              (6.4, 0.76, .io3), (6.8, 0.9, .ioS), (7.3, 1.04, .o3), (7.8, 1, .ioS)])
        let spread = track(u, [(0, 0, .io3), (0.8, -8, .ioS), (1.4, 64, .oBack), (6.2, 64, .io3),
                               (6.8, -10, .i2), (7.1, 0, .o3)])
        let a1 = bob(t, at: 2), a2 = bob(t, at: 3), b1 = bob(t, at: 2.5), b2 = bob(t, at: 3.5)
        let spin = track(u, [(0, 0, .io3), (4, 0, .io3), (5.6, 360, .io3), (6.2, 360, .io3)])

        // The toss: hold, wind back, then fling round into place.
        let windFrom = max(0.9, spinFrom - windLength)
        let rotation = track(b, [(0, 0, .io3), (0.8, -14, .io3), (windFrom, -14, .io3),
                                 (spinFrom, -14 - windAmount, .ioS), (spinTo, 180, .o4)])
        let coil = track(b, [(windFrom, 1, .io3), (spinFrom, 1 - windCoil, .ioS), (spinFrom + 0.35, 1, .o3)])
        let lag = track(b, [(windFrom, 0, .io3), (spinFrom, windAmount * 0.3, .ioS),
                            (spinFrom + 0.4, -10, .o3), (spinFrom + 0.9, 0, .ioS)])
        let slide = b < slideFrom ? 0 : track(b, [(slideFrom, 0, .io3), (slideTo, 1, .io3)])
        let word = b < wordFrom ? 0 : track(b, [(wordFrom, 0, .io3), (wordTo, 1, .io3)])

        return Pose(
            rotation: rotation,
            scale: scale * coil,
            spread: spread,
            hopA: a1.y + a2.y,
            hopB: b1.y + b2.y,
            rotationA: spin - (a1.rotation + a2.rotation) + lag,
            rotationB: spin - (b1.rotation + b2.rotation) + lag,
            x: startX * (1 - slide),
            word: word
        )
    }

    /// The pop as the notes split: 0 to 1 while it plays, nil otherwise.
    static func popProgress(at beat: Double) -> Double? {
        let x = (beat - popAt) / popLength
        return (0...1).contains(x) ? x : nil
    }

    /// One flowy bob: lifts on its beat, floats through the top, eases down.
    private static func bob(_ t: Double, at start: Double) -> (y: Double, rotation: Double) {
        let x = (t - start) / bobFloat
        guard x >= 0, x <= 1.3 else { return (0, 0) }
        let xc = min(1, x), w = pow(xc, 0.7), s = sin(.pi * w)
        let y = x <= 1 ? -bobHeight * (w <= 0.5 ? s : pow(s, 1.8)) : 0
        return (y, bobRock * sin(2 * .pi * xc) * sin(.pi * xc))
    }

    enum Ease {
        case io3, io4, o3, o4, i2, ioS, oBack

        func callAsFunction(_ t: Double) -> Double {
            switch self {
            case .io3: t < 0.5 ? 4 * t * t * t : 1 - pow(-2 * t + 2, 3) / 2
            case .io4: t < 0.5 ? 8 * pow(t, 4) : 1 - pow(-2 * t + 2, 4) / 2
            case .o3: 1 - pow(1 - t, 3)
            case .o4: 1 - pow(1 - t, 4)
            case .i2: t * t
            case .ioS: -(cos(.pi * t) - 1) / 2
            case .oBack: 1 + 2.9 * pow(t - 1, 3) + 1.9 * pow(t - 1, 2)
            }
        }
    }

    /// Keyframes: each key eases in from the one before with its own curve.
    static func track(_ b: Double, _ keys: [(Double, Double, Ease)]) -> Double {
        guard let first = keys.first, b > first.0 else { return keys.first?.1 ?? 0 }
        for i in 1..<keys.count where b <= keys[i].0 {
            let (b0, v0, _) = keys[i - 1], (b1, v1, ease) = keys[i]
            return v0 + (v1 - v0) * ease((b - b0) / (b1 - b0))
        }
        return keys[keys.count - 1].1
    }
}

/// Plays the reveal on the display's clock and calls out its cues.
@MainActor
@Observable
final class RevealPlayer {
    private(set) var beat: Double = 0
    private(set) var isFinished = false
    @ObservationIgnored var onCue: (RevealChoreography.Cue) -> Void = { _ in }
    @ObservationIgnored var onFinish: () -> Void = {}
    @ObservationIgnored private var link: CADisplayLink?
    @ObservationIgnored private var lastTime: CFTimeInterval?

    /// Starts from the first beat.
    func play() {
        stop()
        beat = 0
        isFinished = false
        lastTime = nil
        let link = CADisplayLink(target: DisplayLinkTarget { [weak self] in self?.tick($0) }, selector: #selector(DisplayLinkTarget.fire))
        link.add(to: .main, forMode: .common)
        self.link = link
    }

    /// Lands on the finished lockup at once, with no cues: for reduced motion.
    func finishNow() {
        stop()
        guard !isFinished else { return }
        beat = RevealChoreography.end
        isFinished = true
        onFinish()
    }

    func stop() {
        link?.invalidate()
        link = nil
    }

    /// Moves to `next`, calling out every cue passed on the way and finishing
    /// on the last beat.
    func advance(to next: Double) {
        guard !isFinished else { return }
        let target = min(next, RevealChoreography.end)
        for (at, cue) in RevealChoreography.cues where at > beat && at <= target {
            onCue(cue)
        }
        beat = target
        if target >= RevealChoreography.end {
            isFinished = true
            stop()
            onFinish()
        }
    }

    private func tick(_ link: CADisplayLink) {
        defer { lastTime = link.timestamp }
        guard let lastTime else { return }
        // A long stall (the app left the screen) jumps rather than replaying cues.
        let delta = min(link.timestamp - lastTime, 0.1)
        advance(to: beat + delta / RevealChoreography.secondsPerBeat)
    }
}

/// CADisplayLink retains its target, so it holds this instead of the player.
private final class DisplayLinkTarget: NSObject {
    let action: (CADisplayLink) -> Void
    init(_ action: @escaping (CADisplayLink) -> Void) { self.action = action }
    @objc func fire(_ link: CADisplayLink) { action(link) }
}

/// Draws the reveal at the player's beat, fitted to the lockup's frame.
/// `markOnly` takes the word back: at 1 it has tucked away behind the glyph
/// and faded out, and the glyph stays in its place.
struct LogoRevealView: View, @MainActor Animatable {
    let player: RevealPlayer
    var markOnly: Double = 0
    /// The beat of the Stand-up dance to show, for the mark alone; nil for none.
    var standBeat: Double?
    /// Extra turn for the glyph, in degrees; a multiple of 180 looks at rest.
    /// The glyph passes behind the word as it turns.
    var spin: Double = 0

    var animatableData: AnimatablePair<Double, Double> {
        get { AnimatablePair(markOnly, spin) }
        set { (markOnly, spin) = (newValue.first, newValue.second) }
    }

    var body: some View {
        let markOnly = markOnly, standBeat = standBeat, spin = spin
        // The canvas reaches a frame's height past the lockup on every side, so
        // the notes aren't clipped as they spin, flip and hop out of its frame.
        return Color.clear
            .aspectRatio(SpiralMark.lockupFrame.width / SpiralMark.lockupFrame.height, contentMode: .fit)
            .overlay {
                GeometryReader { geometry in
                    let lockup = geometry.size, margin = lockup.height
                    Canvas { context, _ in
                        context.translateBy(x: margin, y: margin)
                        LogoRevealView.draw(beat: player.beat, markOnly: markOnly, standBeat: standBeat,
                                            spin: spin, in: &context, size: lockup)
                    }
                    .frame(width: lockup.width + 2 * margin, height: lockup.height + 2 * margin)
                    .offset(x: -margin, y: -margin)
                }
            }
        .accessibilityElement()
        .accessibilityLabel("Spiral")
        .accessibilityAddTraits(.isImage)
    }

    static func draw(beat: Double, markOnly: Double = 0, standBeat: Double? = nil, spin: Double = 0,
                     in context: inout GraphicsContext, size: CGSize) {
        let frame = SpiralMark.lockupFrame
        let fit = min(size.width / frame.width, size.height / frame.height)
        context.translateBy(x: (size.width - frame.width * fit) / 2, y: (size.height - frame.height * fit) / 2)
        context.scaleBy(x: fit, y: fit)
        context.translateBy(x: -frame.minX, y: -frame.minY)

        var pose = RevealChoreography.pose(at: beat)
        pose.word *= 1 - markOnly
        // Stand-up takes over the glyph once the reveal's done: upright, which
        // looks the same as the reveal's half turn, as each note is the other
        // turned half way round.
        let stand = standBeat.map(StandUpChoreography.pose(at:)) ?? .rest
        if standBeat != nil {
            pose.rotation = 0
            pose.scale = stand.scale
            pose.spread = 0
            pose.hopA = stand.hopA
            pose.hopB = stand.hopB
            pose.rotationA = stand.rotationA
            pose.rotationB = stand.rotationB
        }
        let ink = GraphicsContext.Shading.color(SpiralMark.ink)
        let accent = GraphicsContext.Shading.color(SpiralMark.accent)
        let c = SpiralMark.center
        let radians = pose.rotation * .pi / 180

        let turn = standBeat == nil ? spin : 0

        // The wordmark, shown only right of the gliding glyph's edge.
        var word = context
        word.opacity = 1 - markOnly
        let half = (190 * abs(cos(radians)) + 95 * abs(sin(radians))) * pose.scale
        let edge = pose.x + c.x + half + RevealChoreography.wordTuck
        word.clip(to: Path(CGRect(x: edge, y: -2000, width: 8000, height: 8000)))
        let wordShift = -(SpiralMark.wordRight - (c.x + 190)) * (1 - pose.word)
        word.translateBy(x: SpiralMark.wordOffset.width + wordShift, y: SpiralMark.wordOffset.height)

        var slide = context
        slide.translateBy(x: pose.x + stand.x, y: stand.y)

        var whole = slide
        whole.translateBy(x: c.x, y: c.y)
        whole.rotate(by: .degrees(pose.rotation + turn))
        whole.scaleBy(x: pose.scale, y: pose.scale)
        whole.translateBy(x: -c.x, y: -c.y)

        // The notes sit apart along their axis; hops stay vertical on screen
        // whatever the glyph's rotation.
        let axis = CGVector(dx: SpiralMark.headA.x - c.x, dy: SpiralMark.headA.y - c.y)
        let length = hypot(axis.dx, axis.dy)
        let dirA = CGVector(dx: axis.dx / length, dy: axis.dy / length)
        func note(_ body: Path, _ accentPath: Path, dir: CGVector, hop: Double, sway: Double = 0,
                  rotation: Double, head: CGPoint) {
            var g = whole
            g.translateBy(x: dir.dx * pose.spread + sway * cos(radians) + hop * sin(radians),
                          y: dir.dy * pose.spread - sway * sin(radians) + hop * cos(radians))
            g.translateBy(x: head.x, y: head.y)
            g.rotate(by: .degrees(rotation))
            g.translateBy(x: -head.x, y: -head.y)
            g.fill(body, with: ink)
            g.clip(to: body)
            g.fill(accentPath, with: accent, style: FillStyle(eoFill: true))
        }
        note(SpiralMark.noteABody, SpiralMark.noteAAccent, dir: dirA, hop: pose.hopA, sway: stand.swayA,
             rotation: pose.rotationA, head: SpiralMark.headA)
        note(SpiralMark.noteBBody, SpiralMark.noteBAccent, dir: CGVector(dx: -dirA.dx, dy: -dirA.dy),
             hop: pose.hopB, sway: stand.swayB, rotation: pose.rotationB, head: SpiralMark.headB)

        // The word goes over the glyph, so a turning glyph passes behind it.
        word.fill(SpiralMark.wordmark, with: ink)

        // The split's pop: a faint glow, a thin ring and six sparks.
        if let x = RevealChoreography.popProgress(at: beat) {
            let size = RevealChoreography.popSize
            let e = RevealChoreography.Ease.o3(x), f = 1 - x
            func circle(_ center: CGPoint, _ r: Double) -> Path {
                Path(ellipseIn: CGRect(x: center.x - r, y: center.y - r, width: 2 * r, height: 2 * r))
            }
            var glow = slide
            glow.opacity = 0.22 * pow(f, 3)
            glow.fill(circle(c, (30 + 30 * e) * size), with: accent)
            var ring = slide
            ring.opacity = 0.75 * pow(f, 1.5)
            ring.stroke(circle(c, (14 + 110 * e) * size), with: accent, lineWidth: 7 * f * sqrt(size))
            var sparks = slide
            sparks.opacity = f
            for i in 0..<6 {
                let angle = Double(i * 60 + 30) * .pi / 180, distance = (34 + 120 * e) * size
                let point = CGPoint(x: c.x + cos(angle) * distance, y: c.y + sin(angle) * distance)
                sparks.fill(circle(point, max(0, 6 * f * sqrt(size))), with: accent)
            }
        }
    }
}
