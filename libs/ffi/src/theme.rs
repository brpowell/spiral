//! The app's theme: the cached `appearance` slot, checked and turned into
//! every colour the app paints, or the built-in Sprig Dark.
//!
//! The host's payload is read here and nowhere else. Swift gets a typed
//! [`AppTheme`] and never parses `payload_json`. A theme is shown only if:
//!
//! - its payload reads as `theme@1` (`spiral_sync::ThemePayload`), and
//! - every colour token the derivation reads is `#rgb` or `#rrggbb`, and the
//!   required ones are there (`spiral_appearance::derive`).
//!
//! Anything else shows Sprig Dark, with a [`SlotReport`] saying why, for
//! `PUT /v1/devices/self/customization/status`. A font this device didn't
//! list doesn't stop a theme: it is shown in the default font, Rubik, and the
//! report says so (`spiral_sync::ThemePayload`).

use crate::customization::CustomizationCache;
use spiral_appearance::{Appearance, Color, Palette, ThemeTokens};
use spiral_sync::{
    Capabilities, CustomizationRevision, CustomizationStatus, ItemId, Slot, SlotKind, SlotState,
    SlotStatus, APPEARANCE_SLOT,
};

/// The built-in theme's authored tokens: Sprig Dark, as
/// `apps/desktop/src-tauri/packs/builtin/themes/spiral.sprig-dark/theme.json`
/// has them. A test keeps the two in step.
const BUILTIN_TOKENS: [(&str, &str); 7] = [
    ("color-bg", "#1a1c12"),
    ("color-text-primary", "#eee8d4"),
    ("color-accent", "#96c836"),
    ("color-danger", "#e07868"),
    ("color-alert-info", "#8eb8bc"),
    ("color-alert-success", "#c4e070"),
    ("color-alert-warning", "#e0b060"),
];
const BUILTIN_FONT: &str = "rubik";
const BUILTIN_ID: &str = "spiral.theme.sprig-dark";
const BUILTIN_NAME: &str = "Sprig Dark";

/// An sRGB colour, 8 bits a channel. `alpha` is 255 for an opaque one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct Rgba {
    pub red: u8,
    pub green: u8,
    pub blue: u8,
    pub alpha: u8,
}

impl From<Color> for Rgba {
    fn from(c: Color) -> Self {
        Rgba {
            red: c.r,
            green: c.g,
            blue: c.b,
            alpha: c.a,
        }
    }
}

/// Whether a theme reads as light or dark: the system appearance to run in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ThemeAppearance {
    Light,
    Dark,
}

/// Every colour of a theme, as `spiral_appearance::Palette` derives them.
/// Names follow the desktop's CSS custom properties.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ThemePalette {
    pub appearance: ThemeAppearance,
    // Authored.
    pub background: Rgba,
    pub text_primary: Rgba,
    pub accent: Rgba,
    pub danger: Rgba,
    pub alert_info: Rgba,
    pub alert_success: Rgba,
    pub alert_warning: Rgba,
    // Surfaces.
    pub surface: Rgba,
    pub surface_raised: Rgba,
    pub border: Rgba,
    pub chrome: Rgba,
    pub raised_sheen: Rgba,
    // Text.
    pub text_secondary: Rgba,
    pub text_muted: Rgba,
    pub text_muted_on_raised: Rgba,
    // Accent companions.
    pub accent_muted: Rgba,
    /// Black or white: a label on an accent fill.
    pub accent_text: Rgba,
    /// The accent, adjusted to read at 4.5:1 on every surface. Also links.
    pub interactive_selected_text: Rgba,
    pub interactive_selected: Rgba,
    // Controls.
    pub control: Rgba,
    pub control_border: Rgba,
    // Washes over `surface`.
    pub danger_background: Rgba,
    pub danger_border: Rgba,
    pub alert_info_background: Rgba,
    pub alert_info_border: Rgba,
    pub alert_success_background: Rgba,
    pub alert_success_border: Rgba,
    pub alert_warning_background: Rgba,
    pub alert_warning_border: Rgba,
}

impl From<&Palette> for ThemePalette {
    fn from(p: &Palette) -> Self {
        ThemePalette {
            appearance: match p.appearance {
                Appearance::Light => ThemeAppearance::Light,
                Appearance::Dark => ThemeAppearance::Dark,
            },
            background: p.bg.into(),
            text_primary: p.text_primary.into(),
            accent: p.accent.into(),
            danger: p.danger.into(),
            alert_info: p.alert_info.into(),
            alert_success: p.alert_success.into(),
            alert_warning: p.alert_warning.into(),
            surface: p.surface.into(),
            surface_raised: p.surface_raised.into(),
            border: p.border.into(),
            chrome: p.chrome.into(),
            raised_sheen: p.raised_sheen.into(),
            text_secondary: p.text_secondary.into(),
            text_muted: p.text_muted.into(),
            text_muted_on_raised: p.text_muted_on_raised.into(),
            accent_muted: p.accent_muted.into(),
            accent_text: p.accent_text.into(),
            interactive_selected_text: p.interactive_selected_text.into(),
            interactive_selected: p.interactive_selected.into(),
            control: p.control.into(),
            control_border: p.control_border.into(),
            danger_background: p.danger_bg.into(),
            danger_border: p.danger_border.into(),
            alert_info_background: p.alert_info_bg.into(),
            alert_info_border: p.alert_info_border.into(),
            alert_success_background: p.alert_success_bg.into(),
            alert_success_border: p.alert_success_border.into(),
            alert_warning_background: p.alert_warning_bg.into(),
            alert_warning_border: p.alert_warning_border.into(),
        }
    }
}

/// The theme the app shows.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AppTheme {
    /// The installed item's effective id: the host's, or the built-in's.
    pub item_id: String,
    pub item_name: String,
    /// Whether it is the host's theme or the built-in one.
    pub from_host: bool,
    /// One of the font ids this device said it has.
    pub font: String,
    pub palette: ThemePalette,
    /// How showing the host's `appearance` slot went, for the status report.
    /// `None` when the host sent none.
    pub report: Option<SlotReport>,
}

/// How a slot went on this device: one entry of
/// `PUT /v1/devices/self/customization/status`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SlotReport {
    pub slot: String,
    /// The item the host sent for the slot.
    pub item_id: Option<String>,
    pub state: SlotReportState,
    /// A short reason for people, such as why a theme fell back.
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum SlotReportState {
    /// The device shows the host's item.
    Shown,
    /// The device shows its built-in item instead.
    Fallback,
    /// The item failed while it ran, and the device stopped it.
    Failed,
}

/// The built-in theme, Sprig Dark: what the app shows before it has a host's
/// theme, and whenever the host's can't be shown.
#[uniffi::export]
pub fn builtin_theme() -> AppTheme {
    let tokens = ThemeTokens::from_pairs(BUILTIN_TOKENS).expect("the built-in tokens read");
    let palette = spiral_appearance::derive(&tokens).expect("the built-in theme derives");
    AppTheme {
        item_id: BUILTIN_ID.to_owned(),
        item_name: BUILTIN_NAME.to_owned(),
        from_host: false,
        font: BUILTIN_FONT.to_owned(),
        palette: (&palette).into(),
        report: None,
    }
}

/// Every font id a theme may name (`spk_format::THEME_FONT_IDS`). The app
/// maps each to a font it has and says so in its hello's capabilities.
#[uniffi::export]
pub fn theme_font_ids() -> Vec<String> {
    spk_format::THEME_FONT_IDS
        .iter()
        .map(|id| (*id).to_owned())
        .collect()
}

/// The body of `PUT /v1/devices/self/customization/status` for `revision`,
/// as JSON.
#[uniffi::export]
pub fn customization_status_json(revision: u64, slots: Vec<SlotReport>) -> String {
    let status = CustomizationStatus {
        revision: CustomizationRevision(revision),
        slots: slots
            .into_iter()
            .map(|report| SlotStatus {
                slot: report.slot,
                item: report
                    .item_id
                    .and_then(|id| serde_json::from_value::<ItemId>(id.into()).ok()),
                state: match report.state {
                    SlotReportState::Shown => SlotState::Shown,
                    SlotReportState::Fallback => SlotState::Fallback,
                    SlotReportState::Failed => SlotState::Failed,
                },
                detail: report.detail,
            })
            .collect(),
    };
    serde_json::to_string(&status).expect("a status serializes")
}

#[uniffi::export]
impl CustomizationCache {
    /// The theme to show: the `appearance` slot on show, if it checks out,
    /// else the built-in one with a report saying why.
    pub fn appearance(&self) -> AppTheme {
        let slot = self.shown_slot(APPEARANCE_SLOT);
        match slot {
            Some(slot) => theme_for(&slot, self.capabilities()),
            None => builtin_theme(),
        }
    }
}

/// The theme for a host's `appearance` slot, or the built-in one with a
/// report saying why it can't be shown.
pub(crate) fn theme_for(slot: &Slot, capabilities: &Capabilities) -> AppTheme {
    let item_id = slot.item.id.to_string();
    let fallback = |detail: String| AppTheme {
        report: Some(SlotReport {
            slot: slot.slot.clone(),
            item_id: Some(item_id.clone()),
            state: SlotReportState::Fallback,
            detail: Some(detail),
        }),
        ..builtin_theme()
    };
    if slot.kind != SlotKind::theme() {
        return fallback(format!("{} is not a theme", slot.kind.as_str()));
    }
    let Some(payload) = slot.theme() else {
        return fallback("the theme's payload doesn't read".to_owned());
    };
    let pairs = payload
        .tokens
        .iter()
        .map(|(key, value)| (key.as_str(), value.as_str()));
    let palette = match ThemeTokens::from_pairs(pairs).and_then(|t| spiral_appearance::derive(&t)) {
        Ok(palette) => palette,
        Err(e) => return fallback(e.to_string()),
    };
    // A device without the theme's font uses its default one.
    let (font, detail) = if capabilities.has_font(&payload.font) {
        (payload.font, None)
    } else {
        let detail = format!(
            "font {:?} isn't on this device; shown in {BUILTIN_FONT}",
            payload.font
        );
        (BUILTIN_FONT.to_owned(), Some(detail))
    };
    AppTheme {
        item_id: item_id.clone(),
        item_name: slot.item.name.clone(),
        from_host: true,
        font,
        palette: (&palette).into(),
        report: Some(SlotReport {
            slot: slot.slot.clone(),
            item_id: Some(item_id),
            state: SlotReportState::Shown,
            detail,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    fn capabilities() -> Capabilities {
        Capabilities {
            kinds: [("theme".to_owned(), [1].into())].into(),
            fonts: ["inter".to_owned(), "rubik".to_owned()].into(),
        }
    }

    fn slot(payload: Value) -> Slot {
        serde_json::from_value(json!({
            "slot": "appearance", "kind": "theme@1",
            "item": { "id": "acme.theme.paper", "version": "1.0.0", "name": "Paper" },
            "payload": payload,
        }))
        .unwrap()
    }

    fn paper() -> Value {
        json!({
            "tokens": {
                "color-bg": "#f7f3ea", "color-text-primary": "#2a2620",
                "color-accent": "#b8501e", "color-danger": "#b3261e",
            },
            "font": "inter",
        })
    }

    #[test]
    fn the_builtin_tokens_are_sprig_darks() {
        let file = include_str!(
            "../../../apps/desktop/src-tauri/packs/builtin/themes/spiral.sprig-dark/theme.json"
        );
        let manifest: Value = serde_json::from_str(file).unwrap();
        let tokens = manifest["tokens"].as_object().unwrap();
        let colours: Vec<(&str, &str)> = tokens
            .iter()
            .filter(|(key, _)| key.starts_with("color-"))
            .map(|(key, value)| (key.as_str(), value.as_str().unwrap()))
            .collect();
        let mut builtin = BUILTIN_TOKENS.to_vec();
        builtin.sort();
        let mut colours = colours;
        colours.sort();
        assert_eq!(builtin, colours);
        assert_eq!(tokens["font-ui"], BUILTIN_FONT);
        assert_eq!(
            format!(
                "{}.theme.{}",
                manifest["publisherId"].as_str().unwrap(),
                manifest["id"].as_str().unwrap()
            ),
            BUILTIN_ID
        );
    }

    #[test]
    fn the_builtin_theme_is_the_brand() {
        let theme = builtin_theme();
        let p = theme.palette;
        let rgb = |c: Rgba| (c.red, c.green, c.blue, c.alpha);
        assert_eq!(p.appearance, ThemeAppearance::Dark);
        assert_eq!(rgb(p.surface), (0x24, 0x26, 0x1b, 255));
        assert_eq!(rgb(p.surface_raised), (0x2d, 0x2f, 0x23, 255));
        assert_eq!(rgb(p.accent_text), (0, 0, 0, 255));
        assert!(!theme.from_host);
        assert_eq!(theme.report, None);
    }

    #[test]
    fn a_valid_theme_is_shown() {
        let theme = theme_for(&slot(paper()), &capabilities());
        assert!(theme.from_host);
        assert_eq!(theme.item_id, "acme.theme.paper");
        assert_eq!(theme.font, "inter");
        assert_eq!(theme.palette.appearance, ThemeAppearance::Light);
        assert_eq!(
            theme.palette.background,
            Rgba {
                red: 0xf7,
                green: 0xf3,
                blue: 0xea,
                alpha: 255
            }
        );
        let report = theme.report.unwrap();
        assert_eq!(report.state, SlotReportState::Shown);
        assert_eq!(report.detail, None);
    }

    #[test]
    fn a_colour_that_isnt_hex_falls_back() {
        let mut payload = paper();
        payload["tokens"]["color-accent"] = json!("rgb(1, 2, 3)");
        let theme = theme_for(&slot(payload), &capabilities());
        assert_eq!(
            theme,
            AppTheme {
                report: theme.report.clone(),
                ..builtin_theme()
            }
        );
        let report = theme.report.unwrap();
        assert_eq!(report.state, SlotReportState::Fallback);
        assert_eq!(report.item_id.as_deref(), Some("acme.theme.paper"));
        assert!(report.detail.unwrap().contains("color-accent"));
    }

    #[test]
    fn a_missing_colour_falls_back() {
        let mut payload = paper();
        payload["tokens"]
            .as_object_mut()
            .unwrap()
            .remove("color-bg");
        let report = theme_for(&slot(payload), &capabilities()).report.unwrap();
        assert_eq!(report.state, SlotReportState::Fallback);
        assert!(report.detail.unwrap().contains("color-bg"));
    }

    #[test]
    fn a_font_the_device_lacks_is_replaced_not_refused() {
        let mut payload = paper();
        payload["font"] = json!("georgia");
        let theme = theme_for(&slot(payload), &capabilities());
        assert!(theme.from_host);
        assert_eq!(theme.item_id, "acme.theme.paper");
        assert_eq!(
            theme.palette,
            theme_for(&slot(paper()), &capabilities()).palette
        );
        assert_eq!(theme.font, BUILTIN_FONT);
        let report = theme.report.unwrap();
        assert_eq!(report.state, SlotReportState::Shown);
        let detail = report.detail.unwrap();
        assert!(
            detail.contains("georgia") && detail.contains("rubik"),
            "{detail}"
        );
    }

    #[test]
    fn a_payload_that_doesnt_read_falls_back() {
        let theme = theme_for(&slot(json!({ "tokens": "nope" })), &capabilities());
        assert!(!theme.from_host);
        assert_eq!(
            theme.report.unwrap().detail.as_deref(),
            Some("the theme's payload doesn't read")
        );
    }

    #[test]
    fn the_status_body_is_the_wire_shape() {
        let json = customization_status_json(
            7,
            vec![SlotReport {
                slot: "appearance".into(),
                item_id: Some("acme.theme.paper".into()),
                state: SlotReportState::Fallback,
                detail: Some("why".into()),
            }],
        );
        let value: Value = serde_json::from_str(&json).unwrap();
        assert_eq!(
            value,
            json!({ "revision": 7, "slots": [{
                "slot": "appearance", "item": "acme.theme.paper",
                "state": "fallback", "detail": "why",
            }]})
        );
    }
}
