import CoreHaptics
import Foundation

/// Haptics under the jingle's sounds, felt with the switch on silent too.
/// Core Haptics rather than UIKit's taps, so the big moments can hit harder
/// and the spins can rumble for as long as they turn. Devices without a
/// Taptic Engine (iPads) get nothing.
@MainActor
final class RevealHaptics {
    private var engine: CHHapticEngine?
    private var players: [String: CHHapticPatternPlayer] = [:]

    init() {
        guard CHHapticEngine.capabilitiesForHardware().supportsHaptics,
              let engine = try? CHHapticEngine() else { return }
        engine.playsHapticsOnly = true
        engine.isAutoShutdownEnabled = true
        try? engine.start()
        self.engine = engine
        makePlayers()
    }

    func play(_ cue: RevealChoreography.Cue) {
        guard let engine else { return }
        do {
            try players[Self.key(cue)]?.start(atTime: CHHapticTimeImmediate)
        } catch {
            // iOS stopped or reset the engine (say, the app went to the
            // background): start it and its players again.
            try? engine.start()
            makePlayers()
            try? players[Self.key(cue)]?.start(atTime: CHHapticTimeImmediate)
        }
    }

    /// Builds each pattern ahead, so a cue plays without delay.
    private func makePlayers() {
        guard let engine else { return }
        for cue in Self.allCues {
            if let pattern = try? Self.pattern(for: cue) {
                players[Self.key(cue)] = try? engine.makePlayer(with: pattern)
            }
        }
    }

    func stop() {
        engine?.stop()
    }

    // MARK: Patterns

    static let allCues: [RevealChoreography.Cue] = [.click, .chime(0), .chime(1), .chime(2), .chime(3), .swish, .toss]

    private static func key(_ cue: RevealChoreography.Cue) -> String {
        switch cue {
        case .click: "click"
        case .chime(let i): "chime\(i)"
        case .swish: "swish"
        case .toss: "toss"
        }
    }

    /// One cue's pattern. Times are in seconds from the cue.
    static func pattern(for cue: RevealChoreography.Cue) throws -> CHHapticPattern {
        switch cue {
        case .click:
            // The notes pop apart: a hard, crisp snap and a lighter echo.
            return try CHHapticPattern(events: [
                tap(at: 0, intensity: 1, sharpness: 0.9),
                tap(at: 0.07, intensity: 0.45, sharpness: 0.7),
            ], parameterCurves: [])
        case .chime(let i):
            // Up the chord: each bob lands firmer and brighter, with a short
            // ring after it.
            let step = Float(i) / 3
            return try CHHapticPattern(events: [
                tap(at: 0, intensity: 0.6 + 0.35 * step, sharpness: 0.35 + 0.4 * step),
                rumble(at: 0.01, length: 0.16, intensity: 0.35 + 0.2 * step, sharpness: 0.3 + 0.3 * step),
            ], parameterCurves: [
                fade(at: 0.01, length: 0.16, from: 1, to: 0),
            ])
        case .swish:
            // The notes spin round each other: a rumble that swells and fades.
            let length = 0.55
            return try CHHapticPattern(events: [
                rumble(at: 0, length: length, intensity: 0.7, sharpness: 0.25),
            ], parameterCurves: [
                CHHapticParameterCurve(parameterID: .hapticIntensityControl, controlPoints: [
                    .init(relativeTime: 0, value: 0.1),
                    .init(relativeTime: length * 0.45, value: 1),
                    .init(relativeTime: length, value: 0),
                ], relativeTime: 0),
            ])
        case .toss:
            // The fling into place: a heavy hit, a whoosh that dies away as the
            // spin slows, and a soft landing as the lockup settles.
            let spin = RevealChoreography.spinLength * RevealChoreography.secondsPerBeat
            return try CHHapticPattern(events: [
                tap(at: 0, intensity: 1, sharpness: 0.45),
                rumble(at: 0, length: spin, intensity: 0.9, sharpness: 0.35),
                tap(at: spin, intensity: 0.55, sharpness: 0.25),
            ], parameterCurves: [
                CHHapticParameterCurve(parameterID: .hapticIntensityControl, controlPoints: [
                    .init(relativeTime: 0, value: 1),
                    .init(relativeTime: spin * 0.35, value: 0.55),
                    .init(relativeTime: spin, value: 0),
                ], relativeTime: 0),
                CHHapticParameterCurve(parameterID: .hapticSharpnessControl, controlPoints: [
                    .init(relativeTime: 0, value: 0.3),
                    .init(relativeTime: spin, value: -0.3),
                ], relativeTime: 0),
            ])
        }
    }

    private static func tap(at time: TimeInterval, intensity: Float, sharpness: Float) -> CHHapticEvent {
        CHHapticEvent(eventType: .hapticTransient, parameters: [
            .init(parameterID: .hapticIntensity, value: intensity),
            .init(parameterID: .hapticSharpness, value: sharpness),
        ], relativeTime: time)
    }

    private static func rumble(
        at time: TimeInterval, length: TimeInterval, intensity: Float, sharpness: Float
    ) -> CHHapticEvent {
        CHHapticEvent(eventType: .hapticContinuous, parameters: [
            .init(parameterID: .hapticIntensity, value: intensity),
            .init(parameterID: .hapticSharpness, value: sharpness),
        ], relativeTime: time, duration: length)
    }

    private static func fade(at time: TimeInterval, length: TimeInterval, from: Float, to: Float) -> CHHapticParameterCurve {
        CHHapticParameterCurve(parameterID: .hapticIntensityControl, controlPoints: [
            .init(relativeTime: 0, value: from),
            .init(relativeTime: length, value: to),
        ], relativeTime: time)
    }
}
