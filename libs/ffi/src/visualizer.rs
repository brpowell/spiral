//! A `visualizer@1` slot's layers, checked again on the device.
//!
//! The host cleaned the layer list, but a device trusts nothing it didn't
//! check: every layer here has a known kind, names a file the slot carries
//! with the right media type, and has finite, clamped numbers. The app only
//! ever hands the visualizer page what comes out of here.

use serde_json::{Map, Value};

use crate::customization::{CachedFile, CachedSlot};
use crate::SpiralError;

/// The most layers the app draws. The host allows 64; a phone draws fewer.
const MAX_LAYERS: usize = 8;

/// CSS `mix-blend-mode` values a layer may ask for.
const BLENDS: &[&str] = &[
    "normal",
    "multiply",
    "screen",
    "overlay",
    "darken",
    "lighten",
    "color-dodge",
    "color-burn",
    "hard-light",
    "soft-light",
    "difference",
    "exclusion",
    "hue",
    "saturation",
    "color",
    "luminosity",
    "plus-lighter",
];

/// How a layer draws.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum VizLayerKind {
    /// A draw module on a 2D canvas, in the sandbox.
    Canvas,
    /// A draw module on WebGL, in the sandbox.
    Webgl,
    Image,
    Video,
}

/// One layer to draw, bottom first.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct VizLayer {
    pub kind: VizLayerKind,
    /// The layer's script or media, in the cache.
    pub file: CachedFile,
    /// Its box, as fractions of the visualizer's size.
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    /// 0–1.
    pub opacity: f64,
    pub scale: f64,
    /// CSS pixels.
    pub translate_x: f64,
    pub translate_y: f64,
    /// Degrees.
    pub rotation: f64,
    /// A CSS `mix-blend-mode`, or `None` for normal.
    pub blend: Option<String>,
    /// Videos only: whether it loops. Defaults to true.
    pub loops: bool,
}

/// The layers of a `visualizer@1` slot from the cache, or why they can't be
/// shown. Layer `drive` maps aren't supported yet: such layers draw with
/// their static values.
#[uniffi::export]
pub fn visualizer_layers(slot: CachedSlot) -> Result<Vec<VizLayer>, SpiralError> {
    let bad = |message: String| SpiralError::InvalidVisualizer { message };
    if slot.kind != spk_format::VISUALIZER_KIND_V1 {
        return Err(bad(format!("kind {:?} isn't visualizer@1", slot.kind)));
    }
    let payload: Value =
        serde_json::from_str(&slot.payload_json).map_err(|e| bad(e.to_string()))?;
    let children = payload
        .get("children")
        .and_then(Value::as_array)
        .filter(|layers| !layers.is_empty())
        .ok_or_else(|| bad("no layers".into()))?;
    if children.len() > MAX_LAYERS {
        return Err(bad(format!("{} layers, over {MAX_LAYERS}", children.len())));
    }
    children
        .iter()
        .enumerate()
        .map(|(index, layer)| {
            let layer = layer
                .as_object()
                .ok_or_else(|| bad(format!("layer {index} isn't an object")))?;
            parse_layer(layer, &slot.files).map_err(|why| bad(format!("layer {index}: {why}")))
        })
        .collect()
}

fn parse_layer(layer: &Map<String, Value>, files: &[CachedFile]) -> Result<VizLayer, String> {
    let kind = match layer.get("kind").and_then(Value::as_str) {
        Some("canvas") => VizLayerKind::Canvas,
        Some("webgl") => VizLayerKind::Webgl,
        Some("image") => VizLayerKind::Image,
        Some("video") => VizLayerKind::Video,
        other => return Err(format!("kind {other:?}")),
    };
    let (field, types): (&str, &[&str]) = match kind {
        VizLayerKind::Canvas | VizLayerKind::Webgl => ("entry", &["text/javascript"]),
        VizLayerKind::Image => ("asset", &["image/png", "image/webp", "image/gif"]),
        VizLayerKind::Video => ("asset", &["video/webm", "video/mp4"]),
    };
    let path = layer
        .get(field)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("no {field}"))?;
    let file = files
        .iter()
        .find(|file| file.path == path)
        .ok_or_else(|| format!("{path:?} isn't one of the slot's files"))?;
    if !types.contains(&file.media_type.as_str()) {
        return Err(format!("{path:?} is {}", file.media_type));
    }
    let (x, y, width, height) = match layer.get("layout") {
        None => (0.0, 0.0, 1.0, 1.0),
        Some(Value::String(fill)) if fill == "fill" => (0.0, 0.0, 1.0, 1.0),
        Some(Value::Object(rect)) => {
            let part = |key: &str| {
                rect.get(key)
                    .and_then(Value::as_f64)
                    .filter(|v| v.is_finite())
                    .ok_or_else(|| format!("layout.{key}"))
            };
            (
                part("x")?.clamp(-1.0, 2.0),
                part("y")?.clamp(-1.0, 2.0),
                part("w")?.clamp(0.0, 2.0),
                part("h")?.clamp(0.0, 2.0),
            )
        }
        Some(_) => return Err("layout".into()),
    };
    let number = |key: &str, default: f64, min: f64, max: f64| match layer.get(key) {
        None => Ok(default),
        Some(value) => value
            .as_f64()
            .filter(|v| v.is_finite())
            .map(|v| v.clamp(min, max))
            .ok_or_else(|| key.to_owned()),
    };
    let blend = match layer.get("blend") {
        None => None,
        Some(Value::String(blend)) if BLENDS.contains(&blend.as_str()) => Some(blend.clone()),
        Some(_) => return Err("blend".into()),
    };
    Ok(VizLayer {
        kind,
        file: file.clone(),
        x,
        y,
        width,
        height,
        opacity: number("opacity", 1.0, 0.0, 1.0)?,
        scale: number("scale", 1.0, 0.0, 16.0)?,
        translate_x: number("translateX", 0.0, -4096.0, 4096.0)?,
        translate_y: number("translateY", 0.0, -4096.0, 4096.0)?,
        rotation: number("rotation", 0.0, -3600.0, 3600.0)?,
        blend,
        loops: layer.get("loop").and_then(Value::as_bool).unwrap_or(true),
    })
}

/// The cover's own colours for visualizers (`trackMetadata.artColors`), from
/// its pixels: `width × height`, RGBA, unpremultiplied. Empty when the cover
/// has no usable colour. Picked as the desktop picks them
/// (`spiral_appearance::art_swatches`); call it once per cover, off the main
/// thread.
#[uniffi::export]
pub fn visualizer_art_swatches(rgba: Vec<u8>, width: u32, height: u32) -> Vec<String> {
    spiral_appearance::art_swatches(&rgba, width, height)
}

/// The colours a visualizer gets: `swatches` from
/// [`visualizer_art_swatches`], or shades of the theme's accent when there are
/// none (no cover, or none usable), as on the desktop.
#[uniffi::export]
pub fn visualizer_art_colors(swatches: Vec<String>, accent: String) -> Vec<String> {
    spiral_appearance::palette_or_default(swatches, Some(&accent))
}

#[cfg(test)]
mod tests {
    #[test]
    fn art_colours_fall_back_to_the_accent() {
        let red = [200u8, 30, 40, 255].repeat(16 * 16);
        let swatches = super::visualizer_art_swatches(red, 16, 16);
        assert!(!swatches.is_empty());
        assert_eq!(
            super::visualizer_art_colors(swatches.clone(), "#3a7bd5".into()),
            swatches
        );
        let white = [255u8; 4].repeat(16 * 16);
        assert!(super::visualizer_art_swatches(white, 16, 16).is_empty());
        let accent = super::visualizer_art_colors(vec![], "#3a7bd5".into());
        assert_eq!(accent[0], "#3a7bd5");
        assert_eq!(accent.len(), 5);
    }

    use super::*;
    use serde_json::json;

    fn file(path: &str, media_type: &str) -> CachedFile {
        CachedFile {
            path: path.into(),
            sha256: "ab".repeat(32),
            size: 10,
            media_type: media_type.into(),
            local_path: format!("/cache/files/{path}"),
        }
    }

    fn slot(children: Value, files: Vec<CachedFile>) -> CachedSlot {
        CachedSlot {
            slot: "visualizer".into(),
            kind: "visualizer@1".into(),
            revision: 3,
            item_id: "spiral.visualizer.wave".into(),
            item_version: "1.0.0".into(),
            item_name: "Wave".into(),
            payload_json: json!({ "children": children }).to_string(),
            files,
        }
    }

    #[test]
    fn reads_layers_with_their_files_and_defaults() {
        let layers = visualizer_layers(slot(
            json!([
                { "kind": "canvas", "layout": "fill", "entry": "index.js" },
                { "kind": "image", "asset": "assets/bg.png",
                  "layout": { "x": 0.1, "y": 0.2, "w": 0.5, "h": 0.5 },
                  "opacity": 0.5, "blend": "screen", "rotation": 12 },
                { "kind": "video", "asset": "assets/v.mp4", "loop": false },
            ]),
            vec![
                file("index.js", "text/javascript"),
                file("assets/bg.png", "image/png"),
                file("assets/v.mp4", "video/mp4"),
            ],
        ))
        .unwrap();
        assert_eq!(layers.len(), 3);
        assert_eq!(layers[0].kind, VizLayerKind::Canvas);
        assert_eq!((layers[0].width, layers[0].opacity), (1.0, 1.0));
        assert_eq!(layers[1].blend.as_deref(), Some("screen"));
        assert_eq!((layers[1].x, layers[1].rotation), (0.1, 12.0));
        assert!(!layers[2].loops);
    }

    #[test]
    fn refuses_layers_a_device_should_not_draw() {
        let js = || vec![file("index.js", "text/javascript")];
        for (children, files) in [
            (json!([]), js()),
            (json!([{ "kind": "iframe", "entry": "index.js" }]), js()),
            (json!([{ "kind": "canvas", "entry": "other.js" }]), js()),
            (json!([{ "kind": "image", "asset": "index.js" }]), js()),
            (
                json!([{ "kind": "canvas", "entry": "index.js", "blend": "url(x)" }]),
                js(),
            ),
            (
                json!([{ "kind": "canvas", "entry": "index.js", "opacity": "1" }]),
                js(),
            ),
            (
                json!([{ "kind": "canvas", "entry": "index.js", "layout": { "x": 0 } }]),
                js(),
            ),
            (
                Value::Array(vec![json!({ "kind": "canvas", "entry": "index.js" }); 9]),
                js(),
            ),
        ] {
            assert!(
                visualizer_layers(slot(children.clone(), files)).is_err(),
                "{children}"
            );
        }
        let mut theme = slot(json!([{ "kind": "canvas", "entry": "index.js" }]), js());
        theme.kind = "theme@1".into();
        assert!(visualizer_layers(theme).is_err());
    }

    #[test]
    fn clamps_numbers() {
        let layers = visualizer_layers(slot(
            json!([{ "kind": "canvas", "entry": "index.js", "opacity": 7,
                     "scale": 1e9, "translateX": -1e9 }]),
            vec![file("index.js", "text/javascript")],
        ))
        .unwrap();
        assert_eq!(layers[0].opacity, 1.0);
        assert_eq!(layers[0].scale, 16.0);
        assert_eq!(layers[0].translate_x, -4096.0);
    }
}
