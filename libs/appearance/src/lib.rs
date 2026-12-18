//! Spiral theme colours: the authored `theme@1` tokens in, every colour the app
//! paints out.
//!
//! A theme authors only its page, ink, accent, danger and (optionally) alert
//! colours. Everything else (the surface ladder, text ladder, washes, borders,
//! chrome, the label colours that keep contrast) is derived here, once, for the
//! desktop and every device. `tests/spec.json` is the specification: the values
//! the desktop computed in CSS and TypeScript before it used this crate. The
//! README says how to regenerate it.

mod art;
mod color;

pub use art::{
    art_palette, art_swatches, default_palette, normalize_palette, palette_or_default,
    ART_SAMPLE_SIDE,
};
pub use color::Color;
use color::{
    contrast_ratio, mix_oklch, mix_oklch_over_alpha, mix_srgb, mix_srgb_clipped, parse_hex, Linear,
    Srgba,
};
use std::fmt;

/// Whether a theme reads as light or dark, from its page colour. Drives form
/// controls, native dialogs, the status bar and which way contrast fixes push.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Appearance {
    Light,
    Dark,
}

impl Appearance {
    pub fn as_str(self) -> &'static str {
        match self {
            Appearance::Light => "light",
            Appearance::Dark => "dark",
        }
    }
}

/// The authorable colour tokens of a `theme@1`. Colours are `#rgb` or `#rrggbb`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThemeTokens {
    /// `color-bg`: the page.
    pub bg: String,
    /// `color-text-primary`: the ink.
    pub text_primary: String,
    /// `color-accent`.
    pub accent: String,
    /// `color-danger`.
    pub danger: String,
    /// `color-alert-info`; Obsidian's when absent.
    pub alert_info: Option<String>,
    /// `color-alert-success`; Obsidian's when absent.
    pub alert_success: Option<String>,
    /// `color-alert-warning`; Obsidian's when absent.
    pub alert_warning: Option<String>,
}

/// Alert colours a theme that leaves them out gets: Obsidian's, as the
/// desktop's `mergeThemeTokens` fills them.
pub const DEFAULT_ALERT_INFO: &str = "#9aa8e8";
pub const DEFAULT_ALERT_SUCCESS: &str = "#7fd492";
pub const DEFAULT_ALERT_WARNING: &str = "#e8c57b";

impl ThemeTokens {
    /// Reads the tokens by their theme.json names (`color-bg`, …), ignoring
    /// any other key (`font-ui`, retired derived tokens).
    pub fn from_pairs<'a, I>(pairs: I) -> Result<Self, Error>
    where
        I: IntoIterator<Item = (&'a str, &'a str)>,
    {
        let mut bg = None;
        let mut text_primary = None;
        let mut accent = None;
        let mut danger = None;
        let mut alert_info = None;
        let mut alert_success = None;
        let mut alert_warning = None;
        for (key, value) in pairs {
            let slot = match key {
                "color-bg" => &mut bg,
                "color-text-primary" => &mut text_primary,
                "color-accent" => &mut accent,
                "color-danger" => &mut danger,
                "color-alert-info" => &mut alert_info,
                "color-alert-success" => &mut alert_success,
                "color-alert-warning" => &mut alert_warning,
                _ => continue,
            };
            *slot = Some(value.to_owned());
        }
        let required =
            |value: Option<String>, token: &'static str| value.ok_or(Error::MissingToken { token });
        Ok(ThemeTokens {
            bg: required(bg, "color-bg")?,
            text_primary: required(text_primary, "color-text-primary")?,
            accent: required(accent, "color-accent")?,
            danger: required(danger, "color-danger")?,
            alert_info,
            alert_success,
            alert_warning,
        })
    }
}

/// Why tokens could not be turned into a palette.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// A required token is missing.
    MissingToken { token: &'static str },
    /// A token is not `#rgb` or `#rrggbb`.
    InvalidColor { token: &'static str, value: String },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::MissingToken { token } => write!(f, "theme token `{token}` is missing"),
            Error::InvalidColor { token, value } => {
                write!(
                    f,
                    "theme token `{token}` is not a #rgb or #rrggbb colour: {value:?}"
                )
            }
        }
    }
}

impl std::error::Error for Error {}

/// Every colour of a theme: the authored ones as given, and the derived ones.
/// Field names follow the desktop's CSS custom properties.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Palette {
    pub appearance: Appearance,

    // Authored.
    pub bg: Color,
    pub text_primary: Color,
    pub accent: Color,
    pub danger: Color,
    pub alert_info: Color,
    pub alert_success: Color,
    pub alert_warning: Color,

    // Surface ladder: the page stepped toward the ink.
    /// Ink 6% over the page.
    pub surface: Color,
    /// Ink 11%: cards and choices.
    pub surface_raised: Color,
    /// Ink 16%.
    pub border: Color,
    /// Top stop of the chrome gradient (header, title bar); it ends at `surface`.
    pub chrome: Color,
    /// Bottom stop of the rail gradient; it starts at `surface`.
    pub rail_end: Color,
    /// Top stop of a raised chip's sheen (white 8% over surface); it ends at `surface`.
    pub raised_sheen: Color,

    // Text ladder: the ink diluted with the page.
    /// Ink 65%.
    pub text_secondary: Color,
    /// Ink 45%.
    pub text_muted: Color,
    /// Muted text pushed toward the ink until it reads at 4.5:1 on `surface_raised`.
    pub text_muted_on_raised: Color,

    // Accent companions.
    /// Accent 40% over the page.
    pub accent_muted: Color,
    /// Black or white, for a label on an accent fill.
    pub accent_text: Color,
    /// The accent, moved toward white or black until a selected label reads at
    /// 4.5:1 on every surface and under the selected wash. Also links.
    pub interactive_selected_text: Color,

    // Washes with alpha.
    /// Accent at 7%.
    pub interactive_hover: Color,
    /// Accent at 12%.
    pub interactive_selected: Color,
    /// Ink at 9%: form fields, secondary buttons.
    pub control: Color,
    /// Ink at 5%.
    pub control_border: Color,
    /// Accent at 12%.
    pub control_hover: Color,
    /// Accent 40% over `control_border`.
    pub control_border_hover: Color,

    // Danger and alert washes: the colour over `surface`, 18% fill, 40% border.
    pub danger_bg: Color,
    pub danger_border: Color,
    pub alert_info_bg: Color,
    pub alert_info_border: Color,
    pub alert_success_bg: Color,
    pub alert_success_border: Color,
    pub alert_warning_bg: Color,
    pub alert_warning_border: Color,

    // Scrollbar thumb: secondary text over the raised surface, in sRGB.
    pub scrollbar_thumb: Color,
    pub scrollbar_thumb_hover: Color,

    /// Ink 75% over the page: small-caps section labels, which keep 4.5:1
    /// on every built-in theme's rail.
    pub text_label: Color,
    /// Accent at 24% and 34%: a selected choice in a grid of options, and
    /// that choice hovered.
    pub interactive_selected_strong: Color,
    pub interactive_selected_strong_hover: Color,

    // The pairing QR code's card. Scanners need dark modules on a light
    // ground, so these stay dark-on-white in every theme, tinted by the accent.
    /// The modules' gradient: the accent deepened until it reads dark on white,
    /// into a near-black with a touch of the accent.
    pub qr_module: Color,
    pub qr_module_end: Color,
    /// The card's face (white with a little accent), lit from above.
    pub qr_card: Color,
    pub qr_card_top: Color,
    pub qr_card_bottom: Color,
    /// The card's side, darker than its face.
    pub qr_edge: Color,
    /// The drop shadow under the card: black on a dark theme, a warmer
    /// accent-tinted shade on a light one.
    pub qr_lift: Color,
}

impl Palette {
    /// The derived colours under the desktop's CSS custom property names
    /// (without `--`), in a stable order.
    pub fn derived(&self) -> [(&'static str, Color); 38] {
        [
            ("color-surface", self.surface),
            ("color-surface-raised", self.surface_raised),
            ("color-border", self.border),
            ("color-chrome", self.chrome),
            ("color-rail-end", self.rail_end),
            ("color-raised-sheen", self.raised_sheen),
            ("color-text-secondary", self.text_secondary),
            ("color-text-muted", self.text_muted),
            ("color-text-muted-on-raised", self.text_muted_on_raised),
            ("color-accent-muted", self.accent_muted),
            ("color-accent-text", self.accent_text),
            (
                "color-interactive-selected-text",
                self.interactive_selected_text,
            ),
            ("color-interactive-hover", self.interactive_hover),
            ("color-interactive-selected", self.interactive_selected),
            ("color-control", self.control),
            ("color-control-border", self.control_border),
            ("color-control-hover", self.control_hover),
            ("color-control-border-hover", self.control_border_hover),
            ("color-danger-bg", self.danger_bg),
            ("color-danger-border", self.danger_border),
            ("color-alert-info-bg", self.alert_info_bg),
            ("color-alert-info-border", self.alert_info_border),
            ("color-alert-success-bg", self.alert_success_bg),
            ("color-alert-success-border", self.alert_success_border),
            ("color-alert-warning-bg", self.alert_warning_bg),
            ("color-alert-warning-border", self.alert_warning_border),
            ("scrollbar-thumb-bg", self.scrollbar_thumb),
            ("scrollbar-thumb-hover-bg", self.scrollbar_thumb_hover),
            ("color-text-label", self.text_label),
            (
                "color-interactive-selected-strong",
                self.interactive_selected_strong,
            ),
            (
                "color-interactive-selected-strong-hover",
                self.interactive_selected_strong_hover,
            ),
            ("color-qr-module", self.qr_module),
            ("color-qr-module-end", self.qr_module_end),
            ("color-qr-card", self.qr_card),
            ("color-qr-card-top", self.qr_card_top),
            ("color-qr-card-bottom", self.qr_card_bottom),
            ("color-qr-edge", self.qr_edge),
            ("color-qr-lift", self.qr_lift),
        ]
    }
}

/// WCAG AA for normal-size text.
pub const MIN_TEXT_CONTRAST: f64 = 4.5;

const SURFACE_INK: f64 = 0.06;
const SURFACE_RAISED_INK: f64 = 0.11;
const BORDER_INK: f64 = 0.16;
const TEXT_SECONDARY_INK: f64 = 0.65;
const TEXT_MUTED_INK: f64 = 0.45;
const SELECTED_WASH_ACCENT: f64 = 0.12;

/// Light or dark from the page colour: light above 0.45 relative luminance.
pub fn appearance_for_background(bg: &str) -> Appearance {
    let Some(rgb) = parse_hex(bg) else {
        return Appearance::Dark;
    };
    // The 0.03928 knee is the desktop's (WCAG 2.0's), kept so the cut-over
    // matches it to the byte.
    let channel = |c: u8| {
        let c = f64::from(c) / 255.0;
        if c <= 0.03928 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    let luminance = 0.2126 * channel(rgb[0]) + 0.7152 * channel(rgb[1]) + 0.0722 * channel(rgb[2]);
    if luminance > 0.45 {
        Appearance::Light
    } else {
        Appearance::Dark
    }
}

/// Derives every colour of a theme from its authored tokens.
pub fn derive(tokens: &ThemeTokens) -> Result<Palette, Error> {
    let parse = |token: &'static str, value: &str| {
        parse_hex(value)
            .map(Linear::from_bytes)
            .ok_or_else(|| Error::InvalidColor {
                token,
                value: value.to_owned(),
            })
    };
    let bg = parse("color-bg", &tokens.bg)?;
    let ink = parse("color-text-primary", &tokens.text_primary)?;
    let accent = parse("color-accent", &tokens.accent)?;
    let danger = parse("color-danger", &tokens.danger)?;
    let alert_info = parse(
        "color-alert-info",
        tokens.alert_info.as_deref().unwrap_or(DEFAULT_ALERT_INFO),
    )?;
    let alert_success = parse(
        "color-alert-success",
        tokens
            .alert_success
            .as_deref()
            .unwrap_or(DEFAULT_ALERT_SUCCESS),
    )?;
    let alert_warning = parse(
        "color-alert-warning",
        tokens
            .alert_warning
            .as_deref()
            .unwrap_or(DEFAULT_ALERT_WARNING),
    )?;
    let appearance = appearance_for_background(&tokens.bg);

    let surface = mix_oklch(ink, bg, SURFACE_INK);
    let surface_raised = mix_oklch(ink, bg, SURFACE_RAISED_INK);
    let text_secondary = mix_oklch(ink, bg, TEXT_SECONDARY_INK);
    let wash = |color: Linear, weight: f64| mix_oklch(color, surface, weight).opaque();

    let control_border = mix_srgb(Srgba::opaque(ink), None, 0.05);
    let light = appearance == Appearance::Light;
    let qr_card = mix_oklch(accent, Linear::WHITE, if light { 0.04 } else { 0.06 });
    let qr_lift = if light {
        mix_oklch_over_alpha(accent, Linear::BLACK, 0.3, 0.25)
    } else {
        Linear::BLACK.with_alpha(0.55)
    };
    let thumb = |weight: f64| {
        mix_srgb(
            Srgba::opaque(text_secondary),
            Some(Srgba::opaque(surface_raised)),
            weight,
        )
        .color()
    };

    Ok(Palette {
        appearance,
        bg: bg.opaque(),
        text_primary: ink.opaque(),
        accent: accent.opaque(),
        danger: danger.opaque(),
        alert_info: alert_info.opaque(),
        alert_success: alert_success.opaque(),
        alert_warning: alert_warning.opaque(),

        surface: surface.opaque(),
        surface_raised: surface_raised.opaque(),
        border: mix_oklch(ink, bg, BORDER_INK).opaque(),
        chrome: mix_oklch(surface_raised, surface, 0.45).opaque(),
        rail_end: mix_oklch(surface_raised, surface, 0.5).opaque(),
        raised_sheen: mix_oklch(Linear::WHITE, surface, 0.08).opaque(),

        text_secondary: text_secondary.opaque(),
        text_muted: mix_oklch(ink, bg, TEXT_MUTED_INK).opaque(),
        text_muted_on_raised: muted_on_raised(bg, ink, MIN_TEXT_CONTRAST).opaque(),

        accent_muted: mix_oklch(accent, bg, 0.4).opaque(),
        accent_text: accent_text(accent).opaque(),
        interactive_selected_text: selected_text(bg, ink, accent, appearance, MIN_TEXT_CONTRAST)
            .opaque(),

        interactive_hover: accent.with_alpha(0.07),
        interactive_selected: accent.with_alpha(SELECTED_WASH_ACCENT),
        control: ink.with_alpha(0.09),
        control_border: control_border.color(),
        control_hover: accent.with_alpha(0.12),
        control_border_hover: mix_srgb(Srgba::opaque(accent), Some(control_border), 0.4).color(),

        danger_bg: wash(danger, 0.18),
        danger_border: wash(danger, 0.4),
        alert_info_bg: wash(alert_info, 0.18),
        alert_info_border: wash(alert_info, 0.4),
        alert_success_bg: wash(alert_success, 0.18),
        alert_success_border: wash(alert_success, 0.4),
        alert_warning_bg: wash(alert_warning, 0.18),
        alert_warning_border: wash(alert_warning, 0.4),

        scrollbar_thumb: thumb(0.35),
        scrollbar_thumb_hover: thumb(0.55),

        text_label: mix_oklch(ink, bg, 0.75).opaque(),
        interactive_selected_strong: accent.with_alpha(0.24),
        interactive_selected_strong_hover: accent.with_alpha(0.34),

        qr_module: mix_oklch(accent, Linear::BLACK, 0.65).opaque(),
        qr_module_end: mix_oklch(accent, Linear::from_bytes([0x05, 0x05, 0x0a]), 0.22).opaque(),
        qr_card: qr_card.opaque(),
        qr_card_top: mix_oklch(qr_card, Linear::WHITE, 0.4).opaque(),
        qr_card_bottom: mix_oklch(qr_card, Linear::BLACK, 0.9).opaque(),
        qr_edge: mix_oklch(
            mix_oklch(qr_card, Linear::BLACK, if light { 0.82 } else { 0.62 }),
            accent,
            0.85,
        )
        .opaque(),
        qr_lift,
    })
}

/// Black or white for a label on the accent: black once the accent's OKLCH
/// lightness reaches 0.71. CSS: `oklch(from accent clamp(0, (0.71 - l) * 999, 1) 0 0)`.
fn accent_text(accent: Linear) -> Linear {
    let lightness = ((0.71 - accent.to_oklch().l) * 999.0).clamp(0.0, 1.0);
    // An achromatic OKLCH colour is the same grey on every channel.
    let grey = lightness.powi(3);
    Linear([grey; 3])
}

/// Muted text that stays at least `min_ratio` against the raised surface:
/// starts at the stock muted mix and adds ink a point at a time.
fn muted_on_raised(bg: Linear, ink: Linear, min_ratio: f64) -> Linear {
    let surface = mix_oklch(ink, bg, SURFACE_RAISED_INK);
    // Stepped by repeated addition, as the desktop did, so the float steps match.
    let mut weight = TEXT_MUTED_INK;
    while weight < 1.0 {
        let candidate = mix_oklch(ink, bg, weight);
        if contrast_ratio(candidate, surface) >= min_ratio {
            return candidate;
        }
        weight += 0.01;
    }
    ink
}

/// The accent for labels that mark a selected item (tabs, sidebar, menus).
///
/// Keeps the accent when it clears `min_ratio` on the page, surface and raised
/// surface, bare and under the selected wash. Otherwise blends it toward white
/// (dark pages) or black (light pages) just far enough, then the other way if
/// that end cannot reach the bar, and as a last resort takes whichever of black
/// and white does better.
fn selected_text(
    bg: Linear,
    ink: Linear,
    accent: Linear,
    appearance: Appearance,
    min_ratio: f64,
) -> Linear {
    let targets: Vec<Linear> = [
        bg,
        mix_oklch(ink, bg, SURFACE_INK),
        mix_oklch(ink, bg, SURFACE_RAISED_INK),
    ]
    .into_iter()
    .flat_map(|surface| {
        [
            surface,
            mix_srgb_clipped(accent, surface, SELECTED_WASH_ACCENT),
        ]
    })
    .collect();
    let worst = |color: Linear| {
        targets
            .iter()
            .map(|&target| contrast_ratio(color, target))
            .fold(f64::INFINITY, f64::min)
    };
    let (preferred, other) = match appearance {
        Appearance::Light => (Linear::BLACK, Linear::WHITE),
        Appearance::Dark => (Linear::WHITE, Linear::BLACK),
    };
    for toward in [preferred, other] {
        for step in 0..=100 {
            let candidate = if step == 0 {
                accent
            } else {
                mix_oklch(accent, toward, 1.0 - f64::from(step) / 100.0)
            };
            if worst(candidate) >= min_ratio {
                return candidate;
            }
        }
    }
    if worst(preferred) >= worst(other) {
        preferred
    } else {
        other
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tokens(bg: &str) -> ThemeTokens {
        ThemeTokens::from_pairs([
            ("color-bg", bg),
            ("color-text-primary", "#222222"),
            ("color-accent", "#3366cc"),
            ("color-danger", "#cc3333"),
            ("font-ui", "inter"),
            ("color-surface", "#ff0000"),
        ])
        .unwrap()
    }

    #[test]
    fn short_hex_pages_get_their_real_appearance() {
        // The desktop's TypeScript read `#fff` as dark; this reads it as light.
        assert_eq!(appearance_for_background("#fff"), Appearance::Light);
        assert_eq!(appearance_for_background("#ffffff"), Appearance::Light);
        assert_eq!(appearance_for_background("#111"), Appearance::Dark);
        assert_eq!(appearance_for_background("not a colour"), Appearance::Dark);
    }

    #[test]
    fn appearance_flips_above_045_luminance() {
        // #bababa is 0.4910 luminance, #b0b0b0 is 0.4342.
        assert_eq!(appearance_for_background("#bababa"), Appearance::Light);
        assert_eq!(appearance_for_background("#b0b0b0"), Appearance::Dark);
    }

    #[test]
    fn ignores_unknown_and_retired_tokens() {
        let tokens = tokens("#f4efe6");
        assert_eq!(tokens.bg, "#f4efe6");
        assert_eq!(tokens.alert_info, None);
    }

    #[test]
    fn missing_alerts_take_obsidians() {
        let palette = derive(&tokens("#f4efe6")).unwrap();
        assert_eq!(palette.alert_info.hex(), DEFAULT_ALERT_INFO);
        assert_eq!(palette.alert_success.hex(), DEFAULT_ALERT_SUCCESS);
        assert_eq!(palette.alert_warning.hex(), DEFAULT_ALERT_WARNING);
    }

    #[test]
    fn a_missing_required_token_is_an_error() {
        let err = ThemeTokens::from_pairs([("color-bg", "#000000")]).unwrap_err();
        assert_eq!(
            err,
            Error::MissingToken {
                token: "color-text-primary"
            }
        );
    }

    #[test]
    fn a_colour_that_is_not_hex_is_an_error() {
        let mut tokens = tokens("#000000");
        tokens.alert_warning = Some("tomato".into());
        assert_eq!(
            derive(&tokens).unwrap_err(),
            Error::InvalidColor {
                token: "color-alert-warning",
                value: "tomato".into()
            }
        );
    }

    #[test]
    fn labels_clear_the_contrast_bar() {
        for (bg, ink) in [
            ("#ffffff", "#222222"),
            ("#f4efe6", "#3d3428"),
            ("#0e0e10", "#f0f0f0"),
            ("#1a1c12", "#eee8d4"),
        ] {
            let mut tokens = tokens(bg);
            tokens.text_primary = ink.into();
            let palette = derive(&tokens).unwrap();
            let ratio = |a: Color, b: Color| {
                let lin = |c: Color| Linear::from_bytes([c.r, c.g, c.b]);
                contrast_ratio(lin(a), lin(b))
            };
            assert!(
                ratio(palette.text_muted_on_raised, palette.surface_raised) >= 4.4,
                "{bg}"
            );
            assert!(
                ratio(palette.interactive_selected_text, palette.bg) >= 4.4,
                "{bg}"
            );
        }
    }
}
