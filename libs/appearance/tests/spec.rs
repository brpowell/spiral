//! Runs `spec.json`: every case's derived colours must match to the byte. See its `about`.

use serde::Deserialize;
use spiral_appearance::{derive, Appearance, ThemeTokens};
use std::collections::BTreeMap;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Spec {
    #[allow(dead_code)]
    about: Vec<String>,
    cases: Vec<Case>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Case {
    name: String,
    #[allow(dead_code)]
    about: Option<String>,
    tokens: BTreeMap<String, String>,
    expect: Expect,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Expect {
    appearance: String,
    colors: BTreeMap<String, String>,
}

fn spec() -> Spec {
    serde_json::from_str(include_str!("spec.json")).expect("spec.json parses")
}

#[test]
fn every_case_matches_the_desktop() {
    let mut failures = Vec::new();
    for case in spec().cases {
        let tokens =
            ThemeTokens::from_pairs(case.tokens.iter().map(|(k, v)| (k.as_str(), v.as_str())))
                .unwrap_or_else(|e| panic!("{}: {e}", case.name));
        let palette = derive(&tokens).unwrap_or_else(|e| panic!("{}: {e}", case.name));

        if palette.appearance.as_str() != case.expect.appearance {
            failures.push(format!(
                "{}: appearance {} != {}",
                case.name,
                palette.appearance.as_str(),
                case.expect.appearance
            ));
        }
        let got: BTreeMap<String, String> = palette
            .derived()
            .iter()
            .map(|(name, color)| (name.to_string(), color.hex()))
            .collect();
        let names: Vec<_> = got.keys().chain(case.expect.colors.keys()).collect();
        for name in names {
            let (have, want) = (got.get(name), case.expect.colors.get(name));
            if have != want {
                failures.push(format!("{}: {name} {have:?} != {want:?}", case.name));
            }
        }
    }
    failures.sort();
    failures.dedup();
    assert!(
        failures.is_empty(),
        "{} mismatches:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

#[test]
fn covers_every_builtin_theme() {
    let dir = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../apps/desktop/src-tauri/packs/builtin/themes"
    );
    let names: Vec<String> = spec().cases.into_iter().map(|c| c.name).collect();
    for entry in std::fs::read_dir(dir).expect("built-in themes") {
        let name = entry.unwrap().file_name().into_string().unwrap();
        assert!(
            names.contains(&name),
            "spec.json has no case for {name}; regenerate it"
        );
    }
}

/// Sprig Dark as `apps/ios/Spiral/Brand/Brand.swift` worked it out by hand.
#[test]
fn sprig_dark_matches_the_ios_brand() {
    let tokens = ThemeTokens::from_pairs([
        ("color-bg", "#1a1c12"),
        ("color-text-primary", "#eee8d4"),
        ("color-accent", "#96c836"),
        ("color-danger", "#e07868"),
    ])
    .unwrap();
    let palette = derive(&tokens).unwrap();
    assert_eq!(palette.appearance, Appearance::Dark);
    assert_eq!(palette.surface.hex(), "#24261b");
    assert_eq!(palette.surface_raised.hex(), "#2d2f23");
    assert_eq!(palette.border.hex(), "#36382c");
    assert_eq!(palette.text_secondary.hex(), "#9c9a89");
    assert_eq!(palette.text_muted.hex(), "#707061");
    assert_eq!(palette.accent_text.hex(), "#000000");
}
