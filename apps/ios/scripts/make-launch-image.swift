#!/usr/bin/env swift
// Renders the launch screen's glyph: the logo reveal's first frame, so the
// launch screen hands off to the reveal (and the splash) without a jump.
// Run from apps/ios after the mark or the intro logo size changes:
//
//   swift scripts/make-launch-image.swift
//
// It reads the note paths from Spiral/Welcome/SpiralMark.swift and writes
// Spiral/Assets.xcassets/LaunchGlyph.imageset: iPhone and iPad sizes, light
// and dark, at each screen scale. The sizes must match
// `WelcomeMetrics.introLogoWidth` for each idiom.

import AppKit
import CoreGraphics
import Foundation

/// The intro lockup's width in points, per idiom (see WelcomeMetrics).
let introWidth: [String: CGFloat] = ["iphone": 280, "ipad": 480]
let scales: [String: [Int]] = ["iphone": [2, 3], "ipad": [2]]

// Glyph space, from SpiralMark.swift.
let lockupWidth: CGFloat = 1841.91
let center = CGPoint(x: 510, y: 501.75)

let here = URL(fileURLWithPath: FileManager.default.currentDirectoryPath)
let markURL = here.appendingPathComponent("Spiral/Welcome/SpiralMark.swift")
let outDir = here.appendingPathComponent("Spiral/Assets.xcassets/LaunchGlyph.imageset")
guard let source = try? String(contentsOf: markURL, encoding: .utf8) else {
    fatalError("Run from apps/ios: can't read \(markURL.path)")
}

func pathData(_ name: String) -> String {
    let regex = try! NSRegularExpression(pattern: "static let \(name) = SVGPath.parse\\(\"([^\"]+)\"\\)")
    let range = NSRange(source.startIndex..., in: source)
    guard let match = regex.firstMatch(in: source, range: range),
          let data = Range(match.range(at: 1), in: source) else {
        fatalError("SpiralMark.swift: no \(name)")
    }
    return String(source[data])
}

/// The mark's paths use absolute M, C and Z only.
func path(_ d: String) -> CGPath {
    let regex = try! NSRegularExpression(pattern: "[MCZ]|-?[\\d.]+")
    let tokens = regex.matches(in: d, range: NSRange(d.startIndex..., in: d))
        .map { String(d[Range($0.range, in: d)!]) }
    let path = CGMutablePath()
    var i = 0
    var command = ""
    func number() -> CGFloat { defer { i += 1 }; return CGFloat(Double(tokens[i])!) }
    func point() -> CGPoint { CGPoint(x: number(), y: number()) }
    while i < tokens.count {
        if Double(tokens[i]) == nil {
            command = tokens[i]
            i += 1
            if command == "Z" { path.closeSubpath() }
            continue
        }
        switch command {
        case "M": path.move(to: point()); command = "L"
        case "L": path.addLine(to: point())
        case "C":
            let c1 = point(), c2 = point()
            path.addCurve(to: point(), control1: c1, control2: c2)
        default: fatalError("unexpected path data after \(command)")
        }
    }
    return path
}

let notes = [
    (body: path(pathData("noteABody")), accent: path(pathData("noteAAccent"))),
    (body: path(pathData("noteBBody")), accent: path(pathData("noteBAccent"))),
]

/// The square around the centre that holds the whole glyph, with a margin.
let span: CGFloat = {
    let bounds = notes.map { $0.body.boundingBoxOfPath }.reduce(CGRect.null) { $0.union($1) }
    let reach = max(center.x - bounds.minX, bounds.maxX - center.x,
                    center.y - bounds.minY, bounds.maxY - center.y)
    return (reach + 8) * 2
}()

func color(_ hex: Int) -> CGColor {
    CGColor(srgbRed: CGFloat((hex >> 16) & 0xFF) / 255, green: CGFloat((hex >> 8) & 0xFF) / 255,
            blue: CGFloat(hex & 0xFF) / 255, alpha: 1)
}
// SpiralMark.ink and .accent.
let palettes: [String: (ink: CGColor, accent: CGColor)] = [
    "light": (color(0x202C0C), color(0x608123)),
    "dark": (color(0xF6EDD6), color(0x96C836)),
]

struct Entry: Encodable {
    let filename: String
    let idiom: String
    let scale: String
    let appearances: [[String: String]]?
}
var entries: [Entry] = []

try? FileManager.default.removeItem(at: outDir)
try FileManager.default.createDirectory(at: outDir, withIntermediateDirectories: true)

for (idiom, width) in introWidth.sorted(by: { $0.key > $1.key }) {
    let fit = width / lockupWidth
    for scale in scales[idiom]! {
        // Whole pixels, and even, so the glyph's centre lands on the image's.
        var pixels = Int((span * fit * CGFloat(scale)).rounded(.up))
        pixels += pixels % 2
        for (appearance, palette) in palettes.sorted(by: { $0.key > $1.key }) {
            let ctx = CGContext(
                data: nil, width: pixels, height: pixels, bitsPerComponent: 8, bytesPerRow: 0,
                space: CGColorSpace(name: CGColorSpace.sRGB)!,
                bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
            )!
            ctx.translateBy(x: 0, y: CGFloat(pixels))
            ctx.scaleBy(x: 1, y: -1)
            ctx.translateBy(x: CGFloat(pixels) / 2, y: CGFloat(pixels) / 2)
            ctx.scaleBy(x: fit * CGFloat(scale), y: fit * CGFloat(scale))
            ctx.translateBy(x: -center.x, y: -center.y)
            for note in notes {
                ctx.setFillColor(palette.ink)
                ctx.addPath(note.body); ctx.fillPath()
                ctx.saveGState()
                ctx.addPath(note.body); ctx.clip()
                ctx.setFillColor(palette.accent)
                ctx.addPath(note.accent); ctx.fillPath(using: .evenOdd)
                ctx.restoreGState()
            }
            let name = "LaunchGlyph-\(idiom)-\(appearance)@\(scale)x.png"
            let data = NSBitmapImageRep(cgImage: ctx.makeImage()!).representation(using: .png, properties: [:])!
            try data.write(to: outDir.appendingPathComponent(name))
            entries.append(Entry(
                filename: name, idiom: idiom, scale: "\(scale)x",
                appearances: appearance == "dark" ? [["appearance": "luminosity", "value": "dark"]] : nil
            ))
        }
    }
}

struct Contents: Encodable {
    let images: [Entry]
    let info = ["author": "xcode", "version": "1"]
}
let encoder = JSONEncoder()
encoder.outputFormatting = [.prettyPrinted, .sortedKeys]
var json = try encoder.encode(Contents(images: entries))
// Asset catalogs want version as a number.
json = String(decoding: json, as: UTF8.self).replacingOccurrences(of: "\"version\" : \"1\"", with: "\"version\" : 1").data(using: .utf8)!
try json.write(to: outDir.appendingPathComponent("Contents.json"))
print("Wrote \(entries.count) launch images to \(outDir.path)")
