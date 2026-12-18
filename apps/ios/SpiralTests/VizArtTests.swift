import SpiralCore
import UIKit
import XCTest
@testable import Spiral

/// The visualizer's cover colours.
final class VizArtTests: XCTestCase {
    private func image(width: Int, height: Int, opaque: Bool = true, _ colour: (Int, Int) -> UIColor) -> UIImage {
        let format = UIGraphicsImageRendererFormat()
        format.scale = 1
        format.opaque = opaque
        return UIGraphicsImageRenderer(size: CGSize(width: width, height: height), format: format).image { context in
            for y in 0..<height {
                for x in 0..<width {
                    colour(x, y).setFill()
                    context.fill(CGRect(x: x, y: y, width: 1, height: 1))
                }
            }
        }
    }

    private func blocks(_ x: Int, _ y: Int, side: Int) -> UIColor {
        switch (x * 3 / side, y * 2 / side) {
        case (0, _): UIColor(red: 200 / 255, green: 30 / 255, blue: 40 / 255, alpha: 1)
        case (1, 0): UIColor(red: 20 / 255, green: 90 / 255, blue: 200 / 255, alpha: 1)
        case (1, _): UIColor(red: 240 / 255, green: 220 / 255, blue: 60 / 255, alpha: 1)
        default: UIColor(red: 30 / 255, green: 160 / 255, blue: 90 / 255, alpha: 1)
        }
    }

    /// The cover is read as straight sRGB, so the swatches are the ones Rust
    /// picks from the same pixels.
    func testCoverColoursAreTheOnesRustPicks() {
        let side = 60
        let swatches = Player.swatches(of: image(width: side, height: side) { blocks($0, $1, side: side) })
        var rgba = Data()
        for y in 0..<side {
            for x in 0..<side {
                var (r, g, b, a) = (CGFloat(0), CGFloat(0), CGFloat(0), CGFloat(0))
                blocks(x, y, side: side).getRed(&r, green: &g, blue: &b, alpha: &a)
                rgba.append(contentsOf: [r, g, b, a].map { UInt8(($0 * 255).rounded()) })
            }
        }
        XCTAssertFalse(swatches.isEmpty)
        XCTAssertEqual(swatches, visualizerArtSwatches(rgba: rgba, width: UInt32(side), height: UInt32(side)))
    }

    /// A large cover is drawn small first, and gives the same colours. Its
    /// blocks line up with the sample grid, so no edge is blended.
    func testALargeCoverIsSampledDown() {
        func cover(side: Int) -> UIImage {
            let format = UIGraphicsImageRendererFormat()
            format.scale = 1
            let quarter = CGFloat(side) / 4
            return UIGraphicsImageRenderer(size: CGSize(width: side, height: side), format: format).image { context in
                for (i, colour) in [UIColor.red, .blue, .yellow, .green].enumerated() {
                    colour.setFill()
                    context.fill(CGRect(x: CGFloat(i) * quarter, y: 0, width: quarter, height: CGFloat(side)))
                }
            }
        }
        let small = Player.swatches(of: cover(side: 128))
        XCTAssertFalse(small.isEmpty)
        XCTAssertEqual(Player.swatches(of: cover(side: 1280)), small)
    }

    /// Half-transparent pixels keep their colour (they're unpremultiplied):
    /// a red that's half see-through still picks red, not a dark red.
    func testTranslucentArtKeepsItsColour() {
        let opaque = Player.swatches(of: image(width: 20, height: 20) { _, _ in .systemRed })
        let translucent = Player.swatches(of: image(width: 20, height: 20, opaque: false) { _, _ in
            UIColor.systemRed.withAlphaComponent(0.6)
        })
        XCTAssertEqual(translucent.first, opaque.first)
    }

    func testNoUsableCoverGetsTheAccentShades() {
        let white = Player.swatches(of: image(width: 20, height: 20) { _, _ in .white })
        XCTAssertEqual(white, [])
        let colours = visualizerArtColors(swatches: white, accent: "#3a7bd5")
        XCTAssertEqual(colours.first, "#3a7bd5")
        XCTAssertEqual(colours.count, 5)
    }

    func testSwatchesAreCachedPerCoverForTheLastFew() {
        var cache = SwatchCache(limit: 2)
        cache["a"] = ["#111111"]
        cache["b"] = ["#222222"]
        cache["a"] = ["#333333"]
        XCTAssertEqual(cache["a"], ["#333333"])
        cache["c"] = []
        XCTAssertNil(cache["a"], "the oldest cover goes first")
        XCTAssertEqual(cache["b"], ["#222222"])
        XCTAssertEqual(cache["c"], [], "a cover with no usable colour is remembered too")
    }
}
