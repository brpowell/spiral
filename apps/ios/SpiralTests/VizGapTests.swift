import SpiralCore
import XCTest
@testable import Spiral

/// What the visualizer draws between tracks.
final class VizGapTests: XCTestCase {
    /// Between tracks the timeline has no frame. The visualizer must still
    /// get a full frame with a flat waveform, its bins decaying, never
    /// nothing: an empty waveform makes Pulse stop drawing its wave.
    func testAGapBetweenTracksDecaysInsteadOfGoingBlank() {
        let hold = AnalyserFrameHold()
        let size = Int(analyserFrameBytes())
        var loud = Data(repeating: 200, count: 128)
        loud.append(Data((0..<256).map { UInt8($0 % 2 == 0 ? 40 : 220) }))
        XCTAssertEqual(hold.frame(frame: loud, now: 10), loud)

        var last = 200
        for step in 1...30 {
            let gap = hold.frame(frame: nil, now: 10 + Double(step) / 60)
            XCTAssertEqual(gap.count, size)
            XCTAssertTrue(gap.dropFirst(128).allSatisfy { $0 == 128 }, "a flat waveform")
            XCTAssertLessThan(Int(gap[0]), last)
            last = Int(gap[0])
            if last == 0 { break }
        }
        XCTAssertLessThan(last, 200)
    }
}

/// How often the visualizer draws.
final class VizFrameRateTests: XCTestCase {
    func testItDrawsSixtyFramesOnlyWhileCharging() {
        let charging = VisualizerHostView.frameRate(lowPower: false, charging: true)
        XCTAssertEqual(charging.maximum, 60)
        XCTAssertEqual(charging.preferred, 60)
        for low in [
            VisualizerHostView.frameRate(lowPower: false, charging: false),
            VisualizerHostView.frameRate(lowPower: true, charging: true),
            VisualizerHostView.frameRate(lowPower: true, charging: false),
        ] {
            XCTAssertEqual(low.maximum, 30)
            XCTAssertEqual(low.preferred, 30)
        }
    }
}
