//! Spiral item format: item manifests (`theme.json`, `skin.json`, `viz.json`, `sound.json`),
//! their validators, `.spk` archives, and the kinds an item reaches a device as.
//!
//! Archive handling sits behind the default `archive` feature. Crates that only need the ids
//! and kinds (the sync protocol, which phones link) turn it off and leave zip out.

#[cfg(feature = "archive")]
mod archive;
mod item;
mod kind;
mod manifest;
mod skin;
mod sound;
mod theme;
mod visualizer;

#[cfg(feature = "archive")]
pub use archive::{
    cleanup_extract_dir, extract_archive, extract_archive_with_limits, extract_zip_bounded,
    find_item_root, write_archive, ExtractLimits, DEFAULT_MAX_COMPRESSION_RATIO,
    DEFAULT_MAX_ENTRIES, DEFAULT_MAX_UNCOMPRESSED_BYTES, DEFAULT_RATIO_CHECK_MIN_BYTES,
};
pub use item::{
    detect_item_type, effective_item_id, item_dir_name, item_id_prefix, item_manifest_filename,
    item_type_folder, item_type_for_manifest_filename, list_item_dirs, parse_item_manifest_json,
    parse_item_manifest_value, read_item_manifest, validate_item_dir, ItemManifest,
};
pub use kind::{
    item_kind, parse_item_kind, KIND_SEPARATOR, KNOWN_KINDS, THEME_KIND_V1, VISUALIZER_KIND_V1,
};
pub use manifest::*;
pub use skin::{
    read_skin_manifest, validate_skin_contribution_at, validate_skin_manifest, SkinManifest,
};
// Re-export skin schema types used by spiral-desktop's runtime loader.
pub use skin::{
    ButtonGroupElement, ButtonGroupFields, CanvasFields, ContainerFields, ControlFields,
    DecorationFields, DigitStripSlot, FramedPanelInset, InputControlFields, InteractiveAssets,
    LayoutBounds, LayoutBoundsOverride, LayoutNode, LayoutTransition, NodeStyle, PlaylistFields,
    Presentation, ScrollStripFields, ScrollStripItem, ScrollStripPresentation, ScrollStripSlide,
    ScrollStripSlideItem, SkinClickEffect, SkinCondition, SkinLifecycleEffect, SkinView,
    SkinViewStateSpec, SkinViewStateTransition, SkinVisualizer, SliderControl, SliderFields,
    SlideshowDeck, SlideshowFields, SlideshowPresentation, SubviewFields, TextControlFields,
    ThumbAssets, TiledFrameAssets, TiledFrameContentInset, TiledFrameExplicitPresentation,
    TiledFrameFields, TiledFramePresentation, TiledFramePresetPresentation, TiledFrameTileDef,
    TiledFrameTileSize, TiledFrameTileSizes, ViewLayout, WindowChrome,
};
pub use sound::{
    read_sound_manifest, validate_sound_contribution_at, SoundManifest, KNOWN_SOUND_CUES,
};
pub use theme::{
    validate_theme_contribution_at, REQUIRED_THEME_TOKEN_KEYS, THEME_COLOR_TOKEN_KEYS,
    THEME_FONT_IDS,
};
pub use visualizer::{
    is_safe_media_asset_path, is_safe_pack_relative_js, validate_visualizer_contribution_at,
    VizManifest,
};

/// JSON Schema documents for item manifests (source of truth).
pub mod schemas {
    pub const THEME_V1: &str = include_str!("../schemas/theme-v1.schema.json");
    pub const SKIN_V1: &str = include_str!("../schemas/skin-v1.schema.json");
    pub const VIZ_V1: &str = include_str!("../schemas/viz-v1.schema.json");
    pub const SOUND_V1: &str = include_str!("../schemas/sound-v1.schema.json");
    pub const PRESENTATION_COMMON: &str =
        include_str!("../schemas/presentation-common.schema.json");
}
