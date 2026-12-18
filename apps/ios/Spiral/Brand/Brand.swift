import CoreText
import SpiralCore
import SwiftUI
import UIKit

/// The colours and type the app is drawn in: the paired computer's theme, or
/// the built-in Sprig Dark. Read it from the environment (`@Environment(\.theme)`).
///
/// Every colour comes from Rust (`libs/ffi`, `spiral-appearance`): the host's
/// authored tokens are checked there and the rest derived exactly as on the
/// desktop. Swift never reads the host's payload or mixes a colour itself.
struct Theme: Equatable, Sendable {
    let itemId: String
    let name: String
    /// The host's theme, rather than the built-in one.
    let fromHost: Bool
    let colorScheme: ColorScheme

    // MARK: Colour (authored)

    /// `color-bg`: the page.
    let background: Color
    /// `color-text-primary`: headings and text.
    let text: Color
    /// `color-accent`: primary buttons, selection, links.
    let accent: Color
    /// `color-danger`.
    let danger: Color
    /// `color-alert-warning`.
    let warning: Color
    /// `color-alert-info`: tips and notes.
    let info: Color
    /// `color-alert-success`.
    let success: Color

    // MARK: Colour (derived)

    /// Ink 6% over the page.
    let surface: Color
    /// Ink 11%: cards and choices.
    let surfaceRaised: Color
    /// Ink 16%.
    let border: Color
    /// Ink 65%: descriptions.
    let textSecondary: Color
    /// Ink 45%: progress and quiet notes.
    let textMuted: Color
    /// Black or white: the label on an accent fill.
    let onAccent: Color
    /// The info alert's wash and border, over the surface.
    let infoBackground: Color
    let infoBorder: Color

    let typeface: Typeface

    /// The theme as a visualizer's frame carries it: CSS colour tokens under
    /// the desktop's names.
    let vizTokens: [String: String]

    init(_ theme: AppTheme) {
        let p = theme.palette
        itemId = theme.itemId
        name = theme.itemName
        fromHost = theme.fromHost
        colorScheme = p.appearance == .light ? .light : .dark
        background = Color(p.background)
        text = Color(p.textPrimary)
        accent = Color(p.accent)
        danger = Color(p.danger)
        warning = Color(p.alertWarning)
        info = Color(p.alertInfo)
        success = Color(p.alertSuccess)
        surface = Color(p.surface)
        surfaceRaised = Color(p.surfaceRaised)
        border = Color(p.border)
        textSecondary = Color(p.textSecondary)
        textMuted = Color(p.textMuted)
        onAccent = Color(p.accentText)
        infoBackground = Color(p.alertInfoBackground)
        infoBorder = Color(p.alertInfoBorder)
        typeface = Typeface(fontId: theme.font)
        vizTokens = [
            "color-bg": p.background.cssHex,
            "color-text-primary": p.textPrimary.cssHex,
            "color-accent": p.accent.cssHex,
            "color-danger": p.danger.cssHex,
            "color-alert-info": p.alertInfo.cssHex,
            "color-alert-success": p.alertSuccess.cssHex,
            "color-alert-warning": p.alertWarning.cssHex,
            "color-surface": p.surface.cssHex,
            "color-surface-raised": p.surfaceRaised.cssHex,
            "color-border": p.border.cssHex,
            "color-text-secondary": p.textSecondary.cssHex,
            "color-text-muted": p.textMuted.cssHex,
            "color-accent-text": p.accentText.cssHex,
        ]
    }

    /// Sprig Dark: lime on olive night, set in Rubik.
    static let builtIn = Theme(builtinTheme())

    /// `--fill-page`: the surface in the top corner, easing into the page.
    var pageFill: LinearGradient {
        LinearGradient(
            stops: [.init(color: surface, location: 0), .init(color: background, location: 0.38)],
            startPoint: UnitPoint(x: 0.25, y: 0), endPoint: UnitPoint(x: 0.75, y: 1))
    }

    // MARK: Type

    /// The theme's font at a CSS weight, scaled with Dynamic Type. The
    /// desktop's weights: 400 for text, 500 for titles and emphasis, 700 for
    /// the largest headings.
    func font(_ size: CGFloat, weight: CGFloat = 400, relativeTo style: UIFont.TextStyle = .body) -> Font {
        let font = typeface.uiFont(size: size, weight: weight)
        return Font(UIFontMetrics(forTextStyle: style).scaledFont(for: font))
    }

    /// The theme's font at a text style's size, as the text size setting
    /// `size` makes it: the size SF has at that style, scaled as SF scales.
    func uiFont(_ style: UIFont.TextStyle, weight: CGFloat = 400, size: DynamicTypeSize) -> UIFont {
        let standard = UITraitCollection(preferredContentSizeCategory: .large)
        let base = UIFont.preferredFont(forTextStyle: style, compatibleWith: standard).pointSize
        return UIFontMetrics(forTextStyle: style).scaledFont(
            for: typeface.uiFont(size: base, weight: weight),
            compatibleWith: UITraitCollection(preferredContentSizeCategory: UIContentSizeCategory(size)))
    }

    /// Text with markdown's bold runs at weight 500. SwiftUI's own bold
    /// can't reach a weight on a variable axis, so each run is its own
    /// styled Text.
    func strong(_ text: AttributedString, size: CGFloat, relativeTo style: UIFont.TextStyle = .body) -> Text {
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

extension Rgba {
    /// `#rrggbb`, or `#rrggbbaa` when not opaque.
    var cssHex: String {
        let rgb = String(format: "#%02x%02x%02x", red, green, blue)
        return alpha == 255 ? rgb : rgb + String(format: "%02x", alpha)
    }
}

extension EnvironmentValues {
    /// The theme to draw in.
    @Entry var theme: Theme = .builtIn
}

extension View {
    /// Draws the app in `theme`: its colours, light or dark, its accent and
    /// its font, easing from the last theme over 200 ms as on the desktop.
    func theme(_ theme: Theme) -> some View {
        // The font reads the theme from the environment, so it goes inside it.
        themeFont(.body)
            .environment(\.theme, theme)
            .tint(theme.accent)
            .preferredColorScheme(theme.colorScheme)
            .animation(.easeInOut(duration: 0.2), value: theme)
    }

    /// A page of a navigation stack on the theme's page colour.
    func themedPage() -> some View {
        modifier(ThemedPage())
    }

    /// The theme's font at an SF text style's size, following Dynamic Type.
    func themeFont(_ style: UIFont.TextStyle, weight: CGFloat = 400) -> some View {
        modifier(ThemeFont(style: style, weight: weight))
    }

    /// Form or list rows on the theme's surface, with its ink and borders,
    /// in place of iOS's grouped greys, and buttons in its accent. Apply to
    /// the rows or their sections; title them with `RowsHeader`.
    ///
    /// `.page` is for a plain list, like the library's: rows straight on the
    /// page, and buttons left to draw themselves (a track row is a button).
    func themedRows(_ fill: RowsFill = .surface) -> some View {
        modifier(ThemedRows(fill: fill))
    }
}

enum RowsFill { case surface, page }

private struct ThemeFont: ViewModifier {
    let style: UIFont.TextStyle
    let weight: CGFloat
    @Environment(\.theme) private var theme
    @Environment(\.dynamicTypeSize) private var size

    func body(content: Content) -> some View {
        content.font(Font(theme.uiFont(style, weight: weight, size: size)))
    }
}

private struct ThemedRows: ViewModifier {
    let fill: RowsFill
    @Environment(\.theme) private var theme

    func body(content: Content) -> some View {
        switch fill {
        case .surface:
            content
                .listRowBackground(theme.surface)
                .listRowSeparatorTint(theme.border)
                .foregroundStyle(theme.text)
                .buttonStyle(RowButtonStyle())
        case .page:
            content
                .listRowBackground(Color.clear)
                .listRowSeparatorTint(theme.border)
                .foregroundStyle(theme.text)
        }
    }
}

/// A button filling a form row: the accent, or the danger colour for a
/// destructive one, dimmed while pressed or disabled.
private struct RowButtonStyle: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        RowButton(configuration: configuration)
    }

    private struct RowButton: View {
        let configuration: Configuration
        @Environment(\.theme) private var theme
        @Environment(\.isEnabled) private var isEnabled

        var body: some View {
            configuration.label
                .foregroundStyle(!isEnabled ? theme.textMuted
                    : configuration.role == .destructive ? theme.danger : theme.accent)
                .opacity(configuration.isPressed ? 0.5 : 1)
                .frame(maxWidth: .infinity, alignment: .leading)
                .contentShape(Rectangle())
        }
    }
}

/// A form section's title or note, in the theme's secondary ink at the
/// footnote size.
struct RowsHeader: View {
    private let text: Text
    @Environment(\.theme) private var theme

    init(_ key: LocalizedStringKey) { text = Text(key) }
    init(verbatim: String) { text = Text(verbatim: verbatim) }

    var body: some View {
        text
            .themeFont(.footnote, weight: 500)
            .foregroundStyle(theme.textSecondary)
    }
}

private struct ThemedPage: ViewModifier {
    @Environment(\.theme) private var theme

    func body(content: Content) -> some View {
        content
            .scrollContentBackground(.hidden)
            .containerBackground(theme.background, for: .navigation)
    }
}

/// A theme's font id (`THEME_FONT_IDS` in `libs/spk-format`) as fonts on this
/// phone: the four the desktop bundles, bundled here too, and iOS's own
/// fonts for the system stacks.
enum Typeface: Equatable, Sendable {
    /// A variable font, by its default instance's PostScript name, with the
    /// weights its axis covers.
    case variable(String, weights: ClosedRange<CGFloat>)
    /// M PLUS Rounded 1c: three static weights, as the desktop bundles it.
    case roundedMplus
    /// A family iOS has, at the nearest weight it has.
    case family(String)
    /// San Francisco, in a design.
    case system(Font.Design)

    /// Every font id a theme may name, from Rust: each maps to a font here,
    /// so all go in the hello's capabilities.
    static let fontIds = themeFontIds()

    init(fontId: String) {
        switch fontId {
        case "inter": self = .variable("Inter-Regular", weights: 100...900)
        case "rubik": self = .variable("Rubik-Light", weights: 300...900)
        case "outfit": self = .variable("Outfit-Thin", weights: 100...900)
        case "m-plus-rounded-1c": self = .roundedMplus
        case "helvetica": self = .family("Helvetica Neue")
        case "verdana": self = .family("Verdana")
        case "trebuchet": self = .family("Trebuchet MS")
        case "georgia": self = .family("Georgia")
        case "palatino": self = .family("Palatino")
        case "monospace": self = .system(.monospaced)
        default: self = .system(.default)
        }
    }

    func uiFont(size: CGFloat, weight: CGFloat) -> UIFont {
        switch self {
        case .variable(let name, let weights):
            let wght = 0x7767_6874 // 'wght'
            let descriptor = UIFontDescriptor(fontAttributes: [
                .name: name,
                UIFontDescriptor.AttributeName(rawValue: kCTFontVariationAttribute as String):
                    [wght: min(max(weight, weights.lowerBound), weights.upperBound)],
            ])
            return UIFont(descriptor: descriptor, size: size)
        case .roundedMplus:
            // No 400 is bundled: text is set at 500, as on the desktop.
            let name = weight <= 600 ? "RoundedMplus1c-Medium" : weight <= 750 ? "RoundedMplus1c-Bold" : "RoundedMplus1c-ExtraBold"
            return UIFont(name: name, size: size) ?? .systemFont(ofSize: size, weight: Self.weight(weight))
        case .family(let family):
            let descriptor = UIFontDescriptor(fontAttributes: [
                .family: family,
                .traits: [UIFontDescriptor.TraitKey.weight: Self.weight(weight)],
            ])
            return UIFont(descriptor: descriptor, size: size)
        case .system(let design):
            let font = UIFont.systemFont(ofSize: size, weight: Self.weight(weight))
            let system: UIFontDescriptor.SystemDesign = switch design {
            case .monospaced: .monospaced
            case .rounded: .rounded
            case .serif: .serif
            default: .default
            }
            guard let descriptor = font.fontDescriptor.withDesign(system) else { return font }
            return UIFont(descriptor: descriptor, size: size)
        }
    }

    /// A CSS weight as UIKit's.
    static func weight(_ css: CGFloat) -> UIFont.Weight {
        switch css {
        case ..<150: .ultraLight
        case ..<250: .thin
        case ..<350: .light
        case ..<450: .regular
        case ..<550: .medium
        case ..<650: .semibold
        case ..<750: .bold
        case ..<850: .heavy
        default: .black
        }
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

    /// A colour from the shared Rust.
    init(_ rgba: Rgba) {
        self.init(.sRGB,
                  red: Double(rgba.red) / 255,
                  green: Double(rgba.green) / 255,
                  blue: Double(rgba.blue) / 255,
                  opacity: Double(rgba.alpha) / 255)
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
        @Environment(\.theme) private var theme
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
                .font(theme.font(small ? 15 : 17, weight: 500, relativeTo: small ? .subheadline : .headline))
                .lineLimit(1)
                .foregroundStyle(primary ? theme.onAccent : (pressed ? theme.text : theme.textSecondary))
                .padding(.vertical, small ? 10 : 17)
                .padding(.horizontal, small ? 18 : 22)
                .frame(maxWidth: small ? nil : .infinity)
                .background {
                    if primary {
                        shape.fill(theme.accent)
                    } else {
                        ButtonFace(shape: shape)
                    }
                    // The sheen, which flattens as the face goes down.
                    shape.fill(LinearGradient(colors: [.white.opacity((primary ? 0.16 : 0.05) * (pressed ? 0.3 : 1)), .clear],
                                              startPoint: .top, endPoint: UnitPoint(x: 0.5, y: 0.55)))
                    // Pressed in, the top edge falls into shade.
                    shape.fill(LinearGradient(colors: [.black.opacity(pressed ? 0.16 : 0), .clear],
                                              startPoint: .top, endPoint: UnitPoint(x: 0.5, y: 0.35)))
                    // Primary's edge: the accent 78% over black.
                    if primary {
                        shape.strokeBorder(.black)
                        shape.strokeBorder(theme.accent.opacity(0.78))
                    } else {
                        shape.strokeBorder(theme.surfaceRaised)
                    }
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
                    // Primary's is the accent 60% over black.
                    ZStack {
                        shape.fill(primary ? .black : theme.surface)
                        if primary { shape.fill(theme.accent.opacity(0.6)) }
                    }
                        .compositingGroup()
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

/// A secondary button's face: white 14% over the surface, laid over it
/// rather than mixed, so it follows any theme.
struct ButtonFace<S: Shape>: View {
    let shape: S
    @Environment(\.theme) private var theme

    var body: some View {
        shape.fill(theme.surface)
        shape.fill(.white.opacity(0.14))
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
