//! The labels the crate fixes for contrast clear WCAG AA where they are painted.
//! Moved from the desktop's `accessibleColor.test.ts` and `Tabs.contrast.test.ts`.

use serde::Deserialize;
use spiral_appearance::{derive, Color, ThemeTokens, MIN_TEXT_CONTRAST};
use std::collections::HashMap;

fn luminance(c: Color) -> f64 {
    let channel = |v: u8| {
        let v = f64::from(v) / 255.0;
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * channel(c.r) + 0.7152 * channel(c.g) + 0.0722 * channel(c.b)
}

fn ratio(a: Color, b: Color) -> f64 {
    let (x, y) = (luminance(a), luminance(b));
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}

/// `color-mix(in srgb, top <alpha>, under)`, the selected wash over a surface.
fn over(top: Color, alpha: f64, under: Color) -> Color {
    let mix = |t: u8, u: u8| (f64::from(t) * alpha + f64::from(u) * (1.0 - alpha)).round() as u8;
    Color {
        r: mix(top.r, under.r),
        g: mix(top.g, under.g),
        b: mix(top.b, under.b),
        a: 255,
    }
}

/// Hex rounding can shave a hair off the exact ratio.
const BAR: f64 = MIN_TEXT_CONTRAST - 0.02;

fn assert_labels_clear_aa(name: &str, tokens: &ThemeTokens, muted: bool) {
    let palette = derive(tokens).unwrap();
    // Selected labels sit on the page, surface and raised surface (tabs on
    // About, in editors, in the track editor), bare and under the selected wash.
    for surface in [palette.bg, palette.surface, palette.surface_raised] {
        for under in [surface, over(palette.accent, 0.12, surface)] {
            let r = ratio(palette.interactive_selected_text, under);
            assert!(
                r >= BAR,
                "{name}: selected label {r:.2}:1 on {}",
                under.hex()
            );
        }
    }
    if muted {
        let r = ratio(palette.text_muted_on_raised, palette.surface_raised);
        assert!(r >= BAR, "{name}: muted on raised {r:.2}:1");
    }
}

#[derive(Deserialize)]
struct ThemeFile {
    tokens: HashMap<String, String>,
}

#[test]
fn every_builtin_theme_clears_aa() {
    let dir = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../apps/desktop/src-tauri/packs/builtin/themes"
    );
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let file: ThemeFile =
            serde_json::from_str(&std::fs::read_to_string(path.join("theme.json")).unwrap())
                .unwrap();
        let tokens =
            ThemeTokens::from_pairs(file.tokens.iter().map(|(k, v)| (k.as_str(), v.as_str())))
                .unwrap();
        assert_labels_clear_aa(&path.display().to_string(), &tokens, true);
    }
}

#[test]
fn user_picked_colours_clear_aa() {
    for (bg, ink, accent) in [
        ("#808080", "#ffffff", "#888800"),
        ("#181512", "#f6f1e8", "#e63946"),
        ("#f3f1e4", "#2a2c18", "#7ab01c"),
        ("#ffffff", "#000000", "#ffff00"),
        ("#000000", "#ffffff", "#000080"),
    ] {
        let tokens = ThemeTokens::from_pairs([
            ("color-bg", bg),
            ("color-text-primary", ink),
            ("color-accent", accent),
            ("color-danger", "#cc3333"),
        ])
        .unwrap();
        // A grey page can leave too little room for muted text; only the label is promised.
        assert_labels_clear_aa(&format!("{bg}/{ink}/{accent}"), &tokens, false);
    }
}

#[test]
fn an_accent_that_already_passes_is_kept() {
    let tokens = ThemeTokens::from_pairs([
        ("color-bg", "#1a1c12"),
        ("color-text-primary", "#eee8d4"),
        ("color-accent", "#96c836"),
        ("color-danger", "#e07868"),
    ])
    .unwrap();
    assert_eq!(
        derive(&tokens).unwrap().interactive_selected_text.hex(),
        "#96c836"
    );
}
