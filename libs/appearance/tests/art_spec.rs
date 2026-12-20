//! Runs `art_spec.json`: the visualizer colours for each image, and for each
//! accent with no art, must match the desktop's to the byte. See its `about`.

use base64::Engine;
use serde::Deserialize;
use spiral_appearance::{art_palette, default_palette};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Spec {
    #[allow(dead_code)]
    about: Vec<String>,
    art: Vec<ArtCase>,
    defaults: Vec<DefaultCase>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ArtCase {
    name: String,
    width: u32,
    height: u32,
    accent: Option<String>,
    rgba: String,
    colors: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DefaultCase {
    accent: Option<String>,
    colors: Vec<String>,
}

fn spec() -> Spec {
    serde_json::from_str(include_str!("art_spec.json")).expect("art_spec.json parses")
}

#[test]
fn art_matches_the_desktop() {
    let spec = spec();
    assert!(spec.art.len() >= 20);
    for case in spec.art {
        let rgba = base64::engine::general_purpose::STANDARD
            .decode(&case.rgba)
            .unwrap();
        let got = art_palette(&rgba, case.width, case.height, case.accent.as_deref());
        assert_eq!(
            got, case.colors,
            "{} with accent {:?}",
            case.name, case.accent
        );
    }
}

#[test]
fn no_art_matches_the_desktop() {
    for case in spec().defaults {
        assert_eq!(
            default_palette(case.accent.as_deref()),
            case.colors,
            "accent {:?}",
            case.accent
        );
    }
}
