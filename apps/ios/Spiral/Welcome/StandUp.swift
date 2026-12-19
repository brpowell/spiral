import Foundation

/// The brandmark's second dance, from the Spiral Logo Motion Lab (Stand-up), at
/// its default settings. The top note flips over the bottom one and lands
/// standing up; the bottom one turns clockwise to stand beside it. Together they
/// jump left leaning back, rest, jump back upright, jump right leaning forward,
/// rest, jump back upright, then turn back into the resting mark.
///
/// Times are in beats at the reveal's tempo; lengths in the glyph's path units.
enum StandUpChoreography {
    static let flipLength: Double = 1.2
    static let turnLength: Double = 1
    static let flipHeight: Double = 300
    static let gap: Double = 240
    static let standingScale: Double = 0.8
    static let hopHeight: Double = 60
    static let jump: Double = 90
    static let tilt: Double = 14
    static let tiltFollowThrough: Double = 0.18

    /// A note stands when its stem is upright: A turned back 42°, and B (A
    /// turned half way round) forward 138°.
    static let standA: Double = -42
    static let standB: Double = 138

    static let flipFrom: Double = 0.5
    static let flipTo = flipFrom + flipLength
    static let turnFrom = flipTo + 0.1
    static let turnTo = turnFrom + turnLength
    static let hopsFrom = max(turnTo + 0.2, 3)
    static let backFrom = hopsFrom + 3.2
    static let backTo = backFrom + flipLength
    /// When the mark is back at rest.
    static let end = backTo
    static var duration: TimeInterval { end * RevealChoreography.secondsPerBeat }

    struct Pose: Equatable {
        /// The whole mark: moved (path units) and scaled about its centre.
        var x: Double
        var y: Double
        var scale: Double
        /// Each note: moved on screen and turned about its head, in degrees.
        var swayA: Double
        var hopA: Double
        var rotationA: Double
        var swayB: Double
        var hopB: Double
        var rotationB: Double

        static let rest = Pose(x: 0, y: 0, scale: 1, swayA: 0, hopA: 0, rotationA: 0, swayB: 0, hopB: 0, rotationB: 0)
    }

    static func pose(at beat: Double) -> Pose {
        let t = min(max(0, beat), end)
        let track = RevealChoreography.track
        let headA = SpiralMark.headA, headB = SpiralMark.headB, c = SpiralMark.center

        // A's head lands beside B's, on B's level, and comes home on the same arc.
        let ax = Double(headB.x) + gap - Double(headA.x), ay = Double(headB.y - headA.y)
        let pa = t < backFrom
            ? RevealChoreography.Ease.io3(clamp((t - flipFrom) / flipLength))
            : 1 - RevealChoreography.Ease.io3(clamp((t - backFrom) / flipLength))
        let flying = (t > flipFrom && t < flipTo) || (t > backFrom && t < backTo)
        let arc = flying ? -flipHeight * sin(.pi * pa) : 0
        let crouch = track(t, [(0, 0, .io3), (flipFrom - 0.05, -12, .ioS), (flipFrom + 0.4, 0, .o3)])
        let turnB = track(t, [(turnFrom, 0, .io3), (turnTo, standB, .oBack), (backFrom, standB, .io3), (backTo, 0, .io3)])

        // Standing, the pair is brought back to the middle and eased down to fit.
        let k = track(t, [(flipTo - 0.3, 0, .io3), (turnTo, 1, .io3), (backFrom, 1, .io3), (backTo, 0, .io3)])
        let scale = 1 + (standingScale - 1) * k
        let pairX = Double(headB.x) + gap / 2 - 20, pairY = Double(headB.y) - 163
        let x = -k * scale * (pairX - Double(c.x)), y = -k * scale * (pairY - Double(c.y))

        // The jumps: a step out each half beat, with a rest after each step out.
        let h = hopsFrom
        let shift = track(t, [(h, 0, .io3), (h + 0.5, -jump, .io3), (h + 1, -jump, .io3), (h + 1.5, 0, .io3),
                              (h + 2, jump, .io3), (h + 2.5, jump, .io3), (h + 3, 0, .io3)])
        let hops = hop(t, at: h) + hop(t, at: h + 1) + hop(t, at: h + 1.5) + hop(t, at: h + 2.5)
        let lean = tilt * (-follow(t, at: h) + follow(t, at: h + 1) + follow(t, at: h + 1.5) - follow(t, at: h + 2.5))

        return Pose(
            x: x, y: y, scale: scale,
            swayA: ax * pa + shift, hopA: ay * pa + arc + hops, rotationA: (360 + standA) * pa + crouch + lean,
            swayB: shift, hopB: hops, rotationB: turnB + lean
        )
    }

    /// A quick jump over half a beat: up fast, down falling.
    private static func hop(_ t: Double, at start: Double) -> Double {
        let x = (t - start) / 0.5
        guard x >= 0, x <= 1 else { return 0 }
        return x < 0.5
            ? -hopHeight * RevealChoreography.Ease.o3(x * 2)
            : -hopHeight * (1 - RevealChoreography.Ease.i2((x - 0.5) * 2))
    }

    /// A lean from 0 to 1: eases in from just before the jump, carries a little
    /// past and settles back as the note lands.
    private static func follow(_ t: Double, at start: Double) -> Double {
        let u = clamp((t - (start - 0.12)) / 0.9)
        let ease = RevealChoreography.Ease.ioS
        return u < 0.6
            ? (1 + tiltFollowThrough) * ease(u / 0.6)
            : 1 + tiltFollowThrough - tiltFollowThrough * ease((u - 0.6) / 0.4)
    }

    private static func clamp(_ x: Double) -> Double { min(1, max(0, x)) }
}
