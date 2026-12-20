import CoreGraphics
import SwiftUI

/// The Spiral logo's geometry, from the desktop app's motion bundle
/// (`apps/desktop/src/vendor/spiral-motion/bundle.js`): two notes (a body and
/// its accent) in glyph space, centred on `center`, and the outlined wordmark,
/// shifted into glyph space by `wordOffset`. Keep in step with that file.
enum SpiralMark {
    static let center = CGPoint(x: 510, y: 501.75)
    /// Where each note pivots when it rocks or spins on its own.
    static let headA = CGPoint(x: 412, y: 511)
    static let headB = CGPoint(x: 608, y: 492)
    static let wordOffset = CGSize(width: 322, height: 163)
    /// The wordmark's right edge, in glyph space.
    static let wordRight: CGFloat = 1975.91
    /// The official lockup's frame, clear space included.
    static let lockupFrame = CGRect(x: 228, y: 69, width: 1841.91, height: 865.5)

    static let noteABody = SVGPath.parse("M353.53 433.66C349.59 435.56 347.03 439.54 343.82 442.46C327.74 457.1 319.55 474.83 322.92 496.98C323.61 501.51 325.65 505.87 327.09 510.19C336.24 537.74 364.43 563.34 388.74 577.75C397.3 582.82 406.86 587.76 416.66 589.97C435.13 594.13 452.74 594.31 470.31 586.74C472.71 585.7 475.03 584.89 477.18 583.32C495.49 569.94 503.88 550.69 501.02 527.94C499.96 519.56 496.21 512.14 492.67 504.64C489.83 498.64 486.85 490.3 481.79 485.99C479.31 482.03 476.83 478.07 474.35 474.11C471.38 469.13 468.4 464.15 465.42 459.16C464.29 457.31 463.15 455.45 462.02 453.59C459.02 444.61 454.86 436.72 454.79 426.9C454.6 401.11 478.72 379.14 496.66 363.39C499.14 361.21 502 359.37 504.38 357.09C525.4 337.01 548 318.36 569.98 299.25C589.76 282.05 608.96 263.89 629.02 246.99C643.7 234.62 657.74 221.38 671.91 208.54C676.9 204.02 685.9 198.71 687.97 191.98C691.11 181.8 684.04 174.99 676.96 168.86C663.71 157.39 655.89 165.21 645.29 174.44C634.26 184.05 623.35 193.67 612.45 203.33C606.03 209.01 599.92 215.25 593.21 220.58C577.91 232.75 563.86 246.75 549.14 259.69C517.49 287.51 486.41 316.16 454.62 343.77C430.91 364.36 407.72 385.43 384.19 406.17C374.71 414.53 361.59 424.22 353.53 433.66Z")
    static let noteBBody = SVGPath.parse("M666.47 569.84C670.41 567.94 672.97 563.96 676.18 561.04C692.26 546.4 700.45 528.67 697.08 506.52C696.39 501.99 694.35 497.63 692.91 493.31C683.76 465.76 655.57 440.16 631.26 425.75C622.7 420.68 613.14 415.74 603.34 413.53C584.87 409.37 567.26 409.19 549.69 416.76C547.29 417.8 544.97 418.61 542.82 420.18C524.51 433.56 516.12 452.81 518.98 475.56C520.04 483.94 523.79 491.36 527.33 498.86C530.17 504.86 533.15 513.2 538.21 517.51C540.69 521.47 543.17 525.43 545.65 529.39C548.62 534.37 551.6 539.35 554.58 544.34C555.71 546.19 556.85 548.05 557.98 549.91C560.98 558.89 565.14 566.78 565.21 576.6C565.4 602.39 541.28 624.36 523.34 640.11C520.86 642.29 518 644.13 515.62 646.41C494.6 666.49 472 685.14 450.02 704.25C430.24 721.45 411.04 739.61 390.98 756.51C376.3 768.88 362.26 782.12 348.09 794.96C343.1 799.48 334.1 804.79 332.03 811.52C328.89 821.7 335.96 828.51 343.04 834.64C356.29 846.11 364.11 838.29 374.71 829.06C385.74 819.45 396.65 809.83 407.55 800.17C413.97 794.49 420.08 788.25 426.79 782.92C442.09 770.75 456.14 756.75 470.86 743.81C502.51 715.99 533.59 687.34 565.38 659.73C589.09 639.14 612.28 618.07 635.81 597.33C645.29 588.97 658.41 579.28 666.47 569.84Z")
    static let noteAAccent = SVGPath.parse("M472.25 476.98C475.17 480.24 478.1 483.49 481.02 486.75C481.28 486.5 481.53 486.24 481.79 485.99C486.85 490.3 489.83 498.64 492.67 504.64C496.21 512.14 499.96 519.56 501.02 527.94C503.88 550.69 495.49 569.94 477.18 583.32C475.03 584.89 472.71 585.7 470.31 586.74C452.74 594.31 435.13 594.13 416.66 589.97C406.86 587.76 397.3 582.82 388.74 577.75C364.43 563.34 336.24 537.74 327.09 510.19C325.65 505.87 323.61 501.51 322.92 496.98C319.55 474.83 327.74 457.1 343.82 442.46C347.03 439.54 349.59 435.56 353.53 433.66C357.2 433.4 360.53 431 364.24 430.22C370.05 429.01 376.1 428.73 382.01 429.14C406.99 430.86 431.49 443.22 450.93 458.53C455.61 462.22 460.24 466.04 464.7 469.98C467.27 472.23 469.47 475.11 472.25 476.98Z")
    static let noteBAccent = SVGPath.parse("M547.75 526.52C544.83 523.26 541.9 520.01 538.98 516.75C538.72 517 538.47 517.26 538.21 517.51C533.15 513.2 530.17 504.86 527.33 498.86C523.79 491.36 520.04 483.94 518.98 475.56C516.12 452.81 524.51 433.56 542.82 420.18C544.97 418.61 547.29 417.8 549.69 416.76C567.26 409.19 584.87 409.37 603.34 413.53C613.14 415.74 622.7 420.68 631.26 425.75C655.57 440.16 683.76 465.76 692.91 493.31C694.35 497.63 696.39 501.99 697.08 506.52C700.45 528.67 692.26 546.4 676.18 561.04C672.97 563.96 670.41 567.94 666.47 569.84C662.8 570.1 659.47 572.5 655.76 573.28C649.95 574.49 643.9 574.77 637.99 574.36C613.01 572.64 588.51 560.28 569.07 544.97C564.39 541.28 559.76 537.46 555.3 533.52C552.73 531.27 550.53 528.39 547.75 526.52Z")
    static let wordmark = SVGPath.parse("M597.9 519.83Q569.34 519.83 543.75 511.33Q518.16 502.83 497.4 484.51Q476.64 466.18 462.56 436.09L512.54 406.01Q529 434.19 550.27 447.61Q571.54 461.03 600.6 461.03Q627.47 461.03 641.26 449.37Q655.06 437.72 655.06 417.96Q655.06 405.94 649.08 396.9Q643.11 387.85 627.6 379.95Q612.09 372.06 583.54 365.32Q542.43 355.16 519.07 340.02Q495.72 324.89 486.34 304.59Q476.97 284.29 476.97 259.8Q476.97 230.46 491.06 208.05Q505.16 185.63 531.6 172.73Q558.05 159.83 594.31 159.83Q636.72 159.83 665.06 176.22Q693.4 192.6 711.55 220.12L661.2 254.04Q646.63 235.77 628.87 227.82Q611.11 219.88 592.24 219.88Q566.75 219.88 553.02 229.87Q539.29 239.87 539.29 258.32Q539.29 274.62 552.59 286.13Q565.9 297.64 604.83 306.91Q647.51 317.29 672.53 331.92Q697.55 346.55 708.34 367.21Q719.14 387.87 719.14 417Q719.14 446.12 704.32 469.29Q689.5 492.46 662.26 506.14Q635.02 519.83 597.9 519.83ZM889.31 517.44Q856.22 517.44 831.69 501.95Q807.16 486.46 793.48 457.42Q779.8 428.38 779.8 388Q779.8 348.13 793.63 319.1Q807.45 290.06 832.06 273.95Q856.66 257.84 889.61 257.84Q923.87 257.84 949.53 274.32Q975.19 290.8 989.56 319.98Q1003.94 349.17 1003.94 388Q1003.94 426.32 989.49 455.58Q975.04 484.84 949.23 501.14Q923.42 517.44 889.31 517.44ZM757.91 608.31V263.51H805.08L820.66 320.23H815.73V448.67H820.66V608.31ZM878.74 460.32Q905.82 460.32 922.92 440.27Q940.02 420.21 940.02 388Q940.02 355.42 922.92 335.11Q905.82 314.8 878.74 314.8Q852.02 314.8 834.78 334.93Q817.53 355.06 817.53 387.64Q817.53 420.21 834.78 440.27Q852.02 460.32 878.74 460.32ZM1106.74 511.77H1043.84V263.51H1106.74ZM1036.8 186.26Q1036.8 168.87 1047.24 158.07Q1057.68 147.27 1075.29 147.27Q1092.68 147.27 1103.22 158.07Q1113.77 168.87 1113.77 186.26Q1113.77 202.99 1103.22 213.72Q1092.68 224.44 1075.29 224.44Q1057.68 224.44 1047.24 213.72Q1036.8 202.99 1036.8 186.26ZM1208.38 263.51 1224.11 331.46V511.77H1161.36V263.51ZM1212.07 362.62 1199.58 357.03V309.47L1204.3 303.73Q1209.82 294.73 1221.04 284.02Q1232.26 273.31 1247.29 265.57Q1262.32 257.84 1278.16 257.84Q1286.07 257.84 1292.79 258.93Q1299.5 260.02 1303.2 262.56V319.34H1287.01Q1253.49 319.34 1236.34 329.83Q1219.18 340.32 1212.07 362.62ZM1399.95 518.73Q1372.02 518.73 1351.33 508.42Q1330.65 498.11 1319.5 479.13Q1308.36 460.15 1308.36 434.47Q1308.36 409.19 1320.05 390.36Q1331.75 371.52 1352.51 360.86Q1373.26 350.2 1400.25 350.2Q1436.4 350.2 1458.74 366.57Q1481.07 382.95 1489.12 412.81L1458.75 409.86V349.15Q1458.75 334.43 1448.59 322.76Q1438.44 311.1 1414.45 311.1Q1400.37 311.1 1383.06 314.48Q1365.74 317.85 1347 326.57L1328.52 280.22Q1350.09 269.62 1374.14 263.73Q1398.19 257.84 1422.34 257.84Q1455.67 257.84 1477.76 269.89Q1499.85 281.95 1510.75 302.84Q1521.65 323.73 1521.65 350.77V511.77H1472.68L1458.94 465.07L1489.12 456.12Q1480.41 486.4 1457.33 502.56Q1434.26 518.73 1399.95 518.73ZM1416.17 469.38Q1435.43 469.38 1447.24 460Q1459.04 450.61 1459.04 434.47Q1459.04 417.96 1447.24 408.75Q1435.43 399.55 1416.17 399.55Q1396.62 399.55 1384.89 408.75Q1373.16 417.96 1373.16 434.47Q1373.16 450.61 1384.89 460Q1396.62 469.38 1416.17 469.38ZM1624.45 514.31Q1608.44 514.31 1595.4 507.37Q1582.36 500.42 1574.6 486.17Q1566.84 471.91 1566.84 449.55V165.73H1628.88V427.49Q1628.88 444.72 1636.16 450.16Q1643.45 455.6 1653.91 455.6V510.41Q1648.04 512.36 1640.12 513.33Q1632.2 514.31 1624.45 514.31Z")

    /// The brand's pair for dark grounds, which the app always is: Cream
    /// strokes and Leaf leaves, as the desktop draws the mark on Sprig Dark.
    static let ink = Color(rgb: 0xF6EDD6)
    static let accent = Color(rgb: 0x96C836)
}

/// Reads the subset of SVG path data the mark uses: absolute `M L H V C Q Z`,
/// with implicit repeats (extra pairs after `M` are line-tos).
enum SVGPath {
    static func parse(_ data: String) -> Path {
        var path = Path()
        var scanner = Tokens(data)
        var command: Character = "M"
        var current = CGPoint.zero
        while let next = scanner.next() {
            switch next {
            case .command(let c):
                command = c
                if c == "Z" || c == "z" {
                    path.closeSubpath()
                    continue
                }
            case .number:
                scanner.pushBack(next)
            }
            switch command {
            case "M":
                current = scanner.point()
                path.move(to: current)
                command = "L"
            case "L":
                current = scanner.point()
                path.addLine(to: current)
            case "H":
                current.x = scanner.number()
                path.addLine(to: current)
            case "V":
                current.y = scanner.number()
                path.addLine(to: current)
            case "C":
                let c1 = scanner.point(), c2 = scanner.point()
                current = scanner.point()
                path.addCurve(to: current, control1: c1, control2: c2)
            case "Q":
                let c = scanner.point()
                current = scanner.point()
                path.addQuadCurve(to: current, control: c)
            default:
                assertionFailure("Unsupported SVG path command \(command)")
                return path
            }
        }
        return path
    }

    private enum Token {
        case command(Character)
        case number(CGFloat)
    }

    private struct Tokens {
        private let chars: [Character]
        private var index = 0
        private var pushed: Token?

        init(_ text: String) { chars = Array(text) }

        mutating func pushBack(_ token: Token) { pushed = token }

        mutating func number() -> CGFloat {
            if case .number(let n) = next() { return n }
            assertionFailure("Expected a number in SVG path data")
            return 0
        }

        mutating func point() -> CGPoint {
            let x = number()
            return CGPoint(x: x, y: number())
        }

        mutating func next() -> Token? {
            if let token = pushed {
                pushed = nil
                return token
            }
            while index < chars.count, chars[index] == " " || chars[index] == "," { index += 1 }
            guard index < chars.count else { return nil }
            let c = chars[index]
            if c.isLetter && c != "e" {
                index += 1
                return .command(c)
            }
            // A number runs until a separator, a letter, a second "-" or a second ".".
            var text = ""
            var seenDot = false
            while index < chars.count {
                let d = chars[index]
                if d == "-" && !text.isEmpty { break }
                if d == "." {
                    if seenDot { break }
                    seenDot = true
                }
                if d == " " || d == "," || (d.isLetter && d != "e") { break }
                text.append(d)
                index += 1
            }
            return .number(CGFloat(Double(text) ?? 0))
        }
    }
}

extension SpiralMark {
    /// The glyph's own bounds, in glyph space: both notes, accents inside.
    static let glyphBounds = noteABody.boundingRect.union(noteBBody.boundingRect)
}

/// The glyph alone, upright, fitted to its frame. Strokes and leaves follow
/// the brand-glyph colours unless the view sets its own (`onTile` for the
/// fixed Cream and Leaf on a Forest tile).
struct SpiralGlyph: View {
    var ink: Color = SpiralMark.ink
    var accent: Color = SpiralMark.accent

    static let onTile = SpiralGlyph(ink: Color(rgb: 0xF6EDD6),
                                    accent: Color(rgb: 0x96C836))

    var body: some View {
        Canvas { context, size in
            let bounds = SpiralMark.glyphBounds
            let fit = min(size.width / bounds.width, size.height / bounds.height)
            context.translateBy(x: (size.width - bounds.width * fit) / 2, y: (size.height - bounds.height * fit) / 2)
            context.scaleBy(x: fit, y: fit)
            context.translateBy(x: -bounds.minX, y: -bounds.minY)
            for (body, leaf) in [(SpiralMark.noteABody, SpiralMark.noteAAccent),
                                 (SpiralMark.noteBBody, SpiralMark.noteBAccent)] {
                context.fill(body, with: .color(ink))
                var clipped = context
                clipped.clip(to: body)
                clipped.fill(leaf, with: .color(accent), style: FillStyle(eoFill: true))
            }
        }
        .aspectRatio(SpiralMark.glyphBounds.width / SpiralMark.glyphBounds.height, contentMode: .fit)
        .accessibilityHidden(true)
    }
}
