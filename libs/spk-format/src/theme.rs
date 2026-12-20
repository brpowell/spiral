//! Theme contribution validation (`theme.json`).

use crate::is_kebab_slug;
use serde::Deserialize;
use std::collections::HashMap;
use std::fs;
use std::path::Path;

#[derive(Debug, Clone, Deserialize)]
struct ThemeFile {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    name: String,
    #[serde(default)]
    #[allow(dead_code)]
    author: String,
    #[serde(default)]
    #[allow(dead_code)]
    description: String,
    #[serde(default)]
    tokens: HashMap<String, String>,
}

/// Required token keys for installing / applying a theme.
///
/// Only the authorable tokens: the surface, border, muted-text and similar washes
/// are derived in CSS from these (the theme editor strips them), so requiring them
/// would reject every theme the editor produces. Mirrors `REQUIRED_THEME_TOKEN_KEYS`
/// in `apps/desktop/src/types/theme.ts`; a desktop test keeps the two in step.
pub const REQUIRED_THEME_TOKEN_KEYS: &[&str] = &[
    "color-bg",
    "color-text-primary",
    "color-accent",
    "color-danger",
    "font-ui",
];

/// Font ids a theme's `font-ui` token may hold: the bundled fonts, then the
/// system stacks. Mirrors `THEME_FONTS` in `apps/desktop/src/lib/ui/fonts.ts`; a
/// desktop test keeps the two in step.
pub const THEME_FONT_IDS: &[&str] = &[
    "inter",
    "rubik",
    "outfit",
    "m-plus-rounded-1c",
    "system-ui",
    "helvetica",
    "verdana",
    "trebuchet",
    "georgia",
    "palatino",
    "monospace",
];

/// Colour tokens a theme may set. Each must be `#rgb` or `#rrggbb`: the forms the
/// shared colour derivation (`libs/appearance`) reads, so every client can derive
/// the rest of the palette from them.
pub const THEME_COLOR_TOKEN_KEYS: &[&str] = &[
    "color-bg",
    "color-text-primary",
    "color-accent",
    "color-danger",
    "color-alert-info",
    "color-alert-success",
    "color-alert-warning",
];

/// `#rgb` or `#rrggbb`, either case.
fn is_theme_color(value: &str) -> bool {
    value
        .strip_prefix('#')
        .is_some_and(|hex| matches!(hex.len(), 3 | 6) && hex.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// Strict theme contribution check used by pack install/export.
pub fn validate_theme_contribution_at(manifest_path: &Path) -> Result<(), String> {
    let contents = fs::read_to_string(manifest_path)
        .map_err(|e| format!("could not read theme {}: {e}", manifest_path.display()))?;
    let file: ThemeFile = serde_json::from_str(&contents)
        .map_err(|e| format!("{} is not valid theme JSON: {e}", manifest_path.display()))?;
    let declared_id = file
        .id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "theme id is required".to_string())?;
    if !is_kebab_slug(declared_id) {
        return Err(format!(
            "theme id must be a kebab-case slug, got: {declared_id}"
        ));
    }
    if file.name.trim().is_empty() {
        return Err("theme name is required".into());
    }
    let mut missing = Vec::new();
    for key in REQUIRED_THEME_TOKEN_KEYS {
        let ok = file
            .tokens
            .get(*key)
            .map(|v| !v.trim().is_empty())
            .unwrap_or(false);
        if !ok {
            missing.push(*key);
        }
    }
    if !missing.is_empty() {
        return Err(format!("missing required tokens: {}", missing.join(", ")));
    }
    let mut not_hex: Vec<String> = THEME_COLOR_TOKEN_KEYS
        .iter()
        .filter_map(|key| {
            let value = file.tokens.get(*key)?.trim();
            (!is_theme_color(value)).then(|| format!("{key} ({value})"))
        })
        .collect();
    if !not_hex.is_empty() {
        not_hex.sort();
        return Err(format!(
            "colour tokens must be #rgb or #rrggbb: {}",
            not_hex.join(", ")
        ));
    }
    let font = file.tokens["font-ui"].trim();
    if !THEME_FONT_IDS.contains(&font) {
        return Err(format!(
            "font-ui must be one of: {} (got {font})",
            THEME_FONT_IDS.join(", ")
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_theme(dir: &std::path::Path, json: &str) -> std::path::PathBuf {
        std::fs::create_dir_all(dir).unwrap();
        let path = dir.join("theme.json");
        std::fs::write(&path, json).unwrap();
        path
    }

    fn tokens_json() -> String {
        let pairs: Vec<String> = REQUIRED_THEME_TOKEN_KEYS
            .iter()
            .map(|k| {
                let value = if *k == "font-ui" { "inter" } else { "#123abc" };
                format!(r#"    "{k}": "{value}""#)
            })
            .collect();
        pairs.join(",\n")
    }

    #[test]
    fn accepts_minimal_valid_theme() {
        let dir = std::env::temp_dir().join(format!("spk-theme-ok-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let json = format!(
            "{{\n  \"id\": \"noir\",\n  \"name\": \"Noir\",\n  \"tokens\": {{\n{}\n  }}\n}}",
            tokens_json()
        );
        let path = write_theme(&dir, &json);
        validate_theme_contribution_at(&path).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn accepts_a_theme_with_only_the_authorable_tokens() {
        // The theme editor strips the derived washes (surface, border, muted text),
        // so a theme made there carries exactly these tokens and must still validate.
        let dir = std::env::temp_dir().join(format!("spk-theme-editor-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = write_theme(
            &dir,
            r##"{ "id": "mine", "name": "Mine", "tokens": {
                "color-bg": "#000", "color-text-primary": "#fff", "color-accent": "#7b8cde",
                "color-danger": "#e06c75",
                "font-ui": "system-ui"
            } }"##,
        );
        validate_theme_contribution_at(&path).unwrap();
        assert_eq!(REQUIRED_THEME_TOKEN_KEYS.len(), 5);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_an_unknown_font_id() {
        let dir = std::env::temp_dir().join(format!("spk-theme-font-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let json = format!(
            "{{\n  \"id\": \"noir\",\n  \"name\": \"Noir\",\n  \"tokens\": {{\n{}\n  }}\n}}",
            tokens_json().replace("\"inter\"", "\"'Inter', sans-serif\"")
        );
        let path = write_theme(&dir, &json);
        let err = validate_theme_contribution_at(&path).unwrap_err();
        assert!(err.contains("font-ui must be one of"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_colours_the_derivation_cannot_read() {
        for (value, ok) in [
            ("#abc", true),
            ("#A1B2C3", true),
            ("rgb(0 0 0)", false),
            ("tomato", false),
            ("#1234", false),
            ("#12345678", false),
            ("#ggg", false),
            ("123abc", false),
        ] {
            let dir = std::env::temp_dir().join(format!(
                "spk-theme-colour-{}-{}",
                std::process::id(),
                value.len()
            ));
            let _ = std::fs::remove_dir_all(&dir);
            let json = format!(
                "{{\n  \"id\": \"noir\",\n  \"name\": \"Noir\",\n  \"tokens\": {{\n{},\n    \"color-alert-info\": \"{value}\"\n  }}\n}}",
                tokens_json()
            );
            let path = write_theme(&dir, &json);
            let result = validate_theme_contribution_at(&path);
            assert_eq!(result.is_ok(), ok, "{value}: {result:?}");
            if !ok {
                assert!(result.unwrap_err().contains("color-alert-info"));
            }
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn rejects_missing_tokens() {
        let dir = std::env::temp_dir().join(format!("spk-theme-bad-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = write_theme(
            &dir,
            r##"{ "id": "noir", "name": "Noir", "tokens": { "color-bg": "#000" } }"##,
        );
        let err = validate_theme_contribution_at(&path).unwrap_err();
        assert!(err.contains("missing required tokens"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
