import CoreText
import SwiftUI
import UIKit

/// The desktop app's default theme, Sprig Dark: lime on olive night, set in
/// Rubik. The authored tokens come from
/// `apps/desktop/src-tauri/packs/builtin/themes/spiral.sprig-dark/theme.json`;
/// the rest are the desktop's own mixes of them (`apps/desktop/src/styles/theme.css`),
/// worked out in OKLCH as the CSS does. The app always runs dark.
enum Brand {
    // MARK: Colour (authored)

    /// `color-bg`: the page.
    static let background = Color(rgb: 0x1A1C12)
    /// `color-text-primary`: headings and text.
    static let text = Color(rgb: 0xEEE8D4)
    /// `color-accent`: primary buttons, selection, links.
    static let accent = Color(rgb: 0x96C836)
    /// `color-danger`.
    static let danger = Color(rgb: 0xE07868)

    // MARK: Colour (derived, as the desktop mixes them)

    /// Text at 6% over the page.
    static let surface = Color(rgb: 0x24261B)
    /// Text at 11%: cards and choices.
    static let surfaceRaised = Color(rgb: 0x2D2F23)
    /// Text at 16%.
    static let border = Color(rgb: 0x36382C)
    /// Text at 65%: descriptions.
    static let textSecondary = Color(rgb: 0x9C9A89)
    /// Text at 45%: progress and quiet notes.
    static let textMuted = Color(rgb: 0x707061)
    /// The label on an accent fill: black, as the accent is light.
    static let onAccent = Color.black
    /// The secondary button's face (white 14% over surface) and edge.
    static let buttonFace = Color(rgb: 0x3E4036)
    static let buttonEdge = Color(rgb: 0x2E2F25)

    /// `--fill-page`: the surface in the top corner, easing into the page.
    static let pageFill = LinearGradient(
        stops: [.init(color: surface, location: 0), .init(color: background, location: 0.38)],
        startPoint: UnitPoint(x: 0.25, y: 0), endPoint: UnitPoint(x: 0.75, y: 1)
    )

    // MARK: Type

    /// Rubik at a weight on its variable axis, scaled with Dynamic Type. The
    /// desktop's weights: 400 for text, 500 for titles and emphasis, 700 for
    /// the largest headings.
    static func font(_ size: CGFloat, weight: CGFloat = 400, relativeTo style: UIFont.TextStyle = .body) -> Font {
        let wght = 0x7767_6874 // 'wght'
        let descriptor = UIFontDescriptor(fontAttributes: [
            .name: "Rubik-Light",
            UIFontDescriptor.AttributeName(rawValue: kCTFontVariationAttribute as String): [wght: weight],
        ])
        let font = UIFont(descriptor: descriptor, size: size)
        return Font(UIFontMetrics(forTextStyle: style).scaledFont(for: font))
    }

    /// Sets markdown's bold runs in Rubik's medium: SwiftUI's own bold can't
    /// reach a weight on its axis.
    static func strong(_ text: AttributedString, size: CGFloat, relativeTo style: UIFont.TextStyle = .body)
        -> AttributedString {
        var text = text
        for run in text.runs where run.inlinePresentationIntent?.contains(.stronglyEmphasized) == true {
            text[run.range].font = font(size, weight: 500, relativeTo: style)
        }
        return text
    }

    /// Makes the bundled fonts available. Call once, before any view draws.
    static func registerFonts(in bundle: Bundle = .main) {
        let urls = bundle.urls(forResourcesWithExtension: "woff2", subdirectory: nil) ?? []
        CTFontManagerRegisterFontURLs(urls as CFArray, .process, true, nil)
    }
}

extension Color {
    /// An sRGB colour from 0xRRGGBB.
    init(rgb: UInt32, opacity: Double = 1) {
        self.init(.sRGB,
                  red: Double((rgb >> 16) & 0xFF) / 255,
                  green: Double((rgb >> 8) & 0xFF) / 255,
                  blue: Double(rgb & 0xFF) / 255,
                  opacity: opacity)
    }
}

// MARK: - Buttons

/// The desktop's buttons at touch size: rounded rectangles with a soft lip.
/// Primary is the accent with a sheen and a black label; secondary is a
/// raised face with secondary text.
struct BrandButtonStyle: ButtonStyle {
    enum Kind { case primary, secondary }
    var kind: Kind = .primary

    @Environment(\.isEnabled) private var isEnabled

    func makeBody(configuration: Configuration) -> some View {
        let shape = RoundedRectangle(cornerRadius: 12, style: .continuous)
        let primary = kind == .primary
        configuration.label
            .font(Brand.font(17, weight: 500, relativeTo: .headline))
            .lineLimit(1)
            .foregroundStyle(primary ? Brand.onAccent : (configuration.isPressed ? Brand.text : Brand.textSecondary))
            .padding(.vertical, 15)
            .padding(.horizontal, 22)
            .frame(maxWidth: .infinity)
            .background {
                shape.fill(primary ? Brand.accent : Brand.buttonFace)
                // The sheen and lip.
                shape.fill(LinearGradient(colors: [.white.opacity(primary ? 0.14 : 0.04), .clear],
                                          startPoint: .top, endPoint: UnitPoint(x: 0.5, y: 0.55)))
                // Primary's edge: the accent 78% over black.
                shape.strokeBorder(primary ? Color(rgb: 0x759C2A) : Brand.buttonEdge)
            }
            .overlay(alignment: .top) {
                // The quiet top highlight.
                shape.strokeBorder(LinearGradient(colors: [.white.opacity(primary ? 0.32 : 0.2), .clear],
                                                  startPoint: .top, endPoint: UnitPoint(x: 0.5, y: 0.12)),
                                   lineWidth: 1)
            }
            .opacity(isEnabled ? 1 : 0.5)
            .offset(y: configuration.isPressed ? 1 : 0)
            .brightness(configuration.isPressed && primary ? 0.04 : 0)
            .animation(.easeOut(duration: 0.12), value: configuration.isPressed)
            .contentShape(shape)
    }
}

extension ButtonStyle where Self == BrandButtonStyle {
    static var brandPrimary: BrandButtonStyle { BrandButtonStyle(kind: .primary) }
    static var brandSecondary: BrandButtonStyle { BrandButtonStyle(kind: .secondary) }
}
