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
    /// `color-alert-warning`.
    static let warning = Color(rgb: 0xE0B060)
    /// `color-danger`.
    static let danger = Color(rgb: 0xE07868)
    /// `color-alert-info`: tips and notes.
    static let info = Color(rgb: 0x8EB8BC)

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
    /// The info alert's wash (info at 18% over surface) and border (40%).
    static let infoBackground = Color(rgb: 0x374038)
    static let infoBorder = Color(rgb: 0x4E605B)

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

    /// Text with markdown's bold runs in Rubik's medium. SwiftUI's own bold
    /// can't reach a weight on its axis, so each run is its own styled Text.
    static func strong(_ text: AttributedString, size: CGFloat, relativeTo style: UIFont.TextStyle = .body) -> Text {
        text.runs.reduce(Text(verbatim: "")) { result, run in
            let bold = run.inlinePresentationIntent?.contains(.stronglyEmphasized) == true
            // Without markdown's bold, which SwiftUI would apply on top as a
            // trait, swapping in a different face.
            var part = AttributedString(text[run.range])
            part.inlinePresentationIntent = nil
            let piece = Text(part).font(font(size, weight: bold ? 500 : 400, relativeTo: style))
            return Text("\(result)\(piece)")
        }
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

/// The desktop's buttons at touch size: rounded rectangles with a soft lip,
/// made physical. Each face sits on a darker base, raised by `depth`; a press
/// pushes it down onto the base, dims the sheen and tucks the shadow in, and it
/// springs back up on release. A tap of haptics lands as the face goes down. Primary is the accent with
/// a black label; secondary is a raised face with secondary text.
struct BrandButtonStyle: ButtonStyle {
    enum Kind { case primary, secondary }
    /// Regular fills a row; small sits inside something, like a panel.
    enum Size { case regular, small }
    var kind: Kind = .primary
    var size: Size = .regular

    /// How far the face stands above its base, and how far a press travels.
    static let depth: CGFloat = 3

    func makeBody(configuration: Configuration) -> some View {
        Pressable(kind: kind, size: size, configuration: configuration)
    }

    private struct Pressable: View {
        let kind: Kind
        let size: Size
        let configuration: Configuration
        @Environment(\.isEnabled) private var isEnabled
        /// The press as drawn: held down for a beat after a quick tap, so the
        /// face always visibly goes down even when the press itself was brief.
        @State private var shownPressed = false
        @State private var pressedAt = Date.distantPast
        /// The shortest time the face stays down.
        private static let minimumPress: TimeInterval = 0.09

        var body: some View {
            let small = size == .small
            let shape = RoundedRectangle(cornerRadius: small ? 10 : 12, style: .continuous)
            let primary = kind == .primary
            let pressed = shownPressed && isEnabled
            let depth = BrandButtonStyle.depth
            // Down fast and firm; back up with a little give.
            let motion: Animation = pressed ? .easeOut(duration: 0.07) : .spring(response: 0.26, dampingFraction: 0.68)

            configuration.label
                .font(Brand.font(small ? 15 : 17, weight: 500, relativeTo: small ? .subheadline : .headline))
                .lineLimit(1)
                .foregroundStyle(primary ? Brand.onAccent : (pressed ? Brand.text : Brand.textSecondary))
                .padding(.vertical, small ? 10 : 17)
                .padding(.horizontal, small ? 18 : 22)
                .frame(maxWidth: small ? nil : .infinity)
                .background {
                    shape.fill(primary ? Brand.accent : Brand.buttonFace)
                    // The sheen, which flattens as the face goes down.
                    shape.fill(LinearGradient(colors: [.white.opacity((primary ? 0.16 : 0.05) * (pressed ? 0.3 : 1)), .clear],
                                              startPoint: .top, endPoint: UnitPoint(x: 0.5, y: 0.55)))
                    // Pressed in, the top edge falls into shade.
                    shape.fill(LinearGradient(colors: [.black.opacity(pressed ? 0.16 : 0), .clear],
                                              startPoint: .top, endPoint: UnitPoint(x: 0.5, y: 0.35)))
                    // Primary's edge: the accent 78% over black.
                    shape.strokeBorder(primary ? Color(rgb: 0x759C2A) : Brand.buttonEdge)
                }
                .overlay {
                    // The top highlight, the lip catching the light.
                    shape.strokeBorder(LinearGradient(colors: [.white.opacity((primary ? 0.36 : 0.22) * (pressed ? 0.25 : 1)), .clear],
                                                      startPoint: .top, endPoint: UnitPoint(x: 0.5, y: 0.12)),
                                       lineWidth: 1)
                }
                .offset(y: pressed ? depth - 1 : 0)
                .background(alignment: .top) {
                    // The base the face is pushed onto, and its shadow on the page.
                    shape.fill(primary ? Color(rgb: 0x5A7A1C) : Color(rgb: 0x26281D))
                        .offset(y: depth)
                        .shadow(color: .black.opacity(pressed ? 0.2 : 0.3), radius: pressed ? 1 : 3, y: pressed ? 1 : 2)
                }
                .padding(.bottom, depth)
                .scaleEffect(pressed ? 0.99 : 1)
                .opacity(isEnabled ? 1 : 0.5)
                .animation(motion, value: pressed)
                .contentShape(shape)
                .onChange(of: configuration.isPressed) { _, isPressed in
                    if isPressed {
                        pressedAt = .now
                        shownPressed = true
                    } else {
                        let press = pressedAt
                        let wait = max(0, Self.minimumPress - Date.now.timeIntervalSince(press))
                        Task { @MainActor in
                            try? await Task.sleep(for: .seconds(wait))
                            // Unless a new press began meanwhile.
                            if pressedAt == press { shownPressed = false }
                        }
                    }
                }
                // A tap as the face bottoms out, on touch down.
                .sensoryFeedback(.impact(flexibility: .rigid, intensity: 0.8), trigger: pressed) { was, now in
                    !was && now
                }
        }
    }
}

extension ButtonStyle where Self == BrandButtonStyle {
    static var brandPrimary: BrandButtonStyle { BrandButtonStyle(kind: .primary) }
    static var brandSecondary: BrandButtonStyle { BrandButtonStyle(kind: .secondary) }
}

/// A button in the brand style: `BrandButton("Yes") { … }`.
struct BrandButton<Label: View>: View {
    var kind: BrandButtonStyle.Kind = .primary
    var size: BrandButtonStyle.Size = .regular
    let action: () -> Void
    @ViewBuilder let label: () -> Label

    var body: some View {
        Button(action: action, label: label)
            .buttonStyle(BrandButtonStyle(kind: kind, size: size))
    }
}

extension BrandButton where Label == Text {
    init(_ title: LocalizedStringKey, kind: BrandButtonStyle.Kind = .primary,
         size: BrandButtonStyle.Size = .regular, action: @escaping () -> Void) {
        self.init(kind: kind, size: size, action: action) { Text(title) }
    }
}
