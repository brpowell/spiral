//! What a host shows on its devices: themes, visualizers and later more.
//!
//! Devices never receive `.spk` packs. The host resolves what each device should show, slot by
//! slot, and the device renders it:
//!
//! - `PUT /v1/devices/self` carries the device's [`Capabilities`] in its hello: the kinds and
//!   majors it renders, and the fonts it has.
//! - `GET /v1/customization` answers with a [`CustomizationResponse`]: a [`CustomizationRevision`]
//!   and one [`Slot`] per thing the device shows.
//! - `GET /v1/files/{sha256}` serves each file a slot names, by its [`FileHash`].
//! - The live channel's `customization_changed` notice says the revision moved on.
//! - `PUT /v1/devices/self/customization/status` optionally takes a [`CustomizationStatus`],
//!   so the host can say when a device couldn't show something.
//!
//! A slot's kind is `<item type>@<major>` (see `spk_format::THEME_KIND_V1`). A slot of a kind
//! this build doesn't know still reads: [`CustomizationResponse::renderable`] skips it, and the
//! device keeps its built-in item for that slot. A slot that doesn't read at all (a malformed
//! hash, a newer host's shape) is dropped on its own, never the whole response.

use serde::de::{DeserializeOwned, IgnoredAny};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

/// The slot for the app's colours and font.
pub const APPEARANCE_SLOT: &str = "appearance";
/// The slot for the now-playing visualizer.
pub const VISUALIZER_SLOT: &str = "visualizer";

/// Counts changes to what a host shows its devices. Any change in any slot takes the next
/// revision; the host's ETag for `GET /v1/customization` is made from it.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct CustomizationRevision(pub u64);

impl fmt::Display for CustomizationRevision {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

/// The body of `GET /v1/customization`: everything one device should show now.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CustomizationResponse {
    pub revision: CustomizationRevision,
    /// Slots that don't read are left out, so the device shows its
    /// built-in item for those alone.
    #[serde(deserialize_with = "readable_slots")]
    pub slots: Vec<Slot>,
}

/// Reads each slot on its own, dropping the ones this build can't read.
fn readable_slots<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<Slot>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Lenient {
        // Boxed: with serde_json's `preserve_order` (desktop turns it on) a
        // slot is big enough for clippy's `large_enum_variant`.
        Readable(Box<Slot>),
        Unreadable(IgnoredAny),
    }
    Ok(Vec::<Lenient>::deserialize(d)?
        .into_iter()
        .filter_map(|slot| match slot {
            Lenient::Readable(slot) => Some(*slot),
            Lenient::Unreadable(_) => None,
        })
        .collect())
}

impl CustomizationResponse {
    /// The slots a device with `capabilities` can render. The rest are of kinds it doesn't know;
    /// it shows its built-in item there.
    pub fn renderable<'a>(
        &'a self,
        capabilities: &'a Capabilities,
    ) -> impl Iterator<Item = &'a Slot> + 'a {
        self.slots
            .iter()
            .filter(move |slot| capabilities.supports(&slot.kind))
    }

    /// The slot named `slot`, if the host filled it.
    pub fn slot(&self, slot: &str) -> Option<&Slot> {
        self.slots.iter().find(|s| s.slot == slot)
    }

    /// Every file any slot names, once each. A device cache keeps these and drops the rest.
    pub fn file_hashes(&self) -> BTreeSet<&FileHash> {
        self.slots
            .iter()
            .flat_map(|slot| slot.files.iter().map(|file| &file.sha256))
            .collect()
    }
}

/// One thing a device shows, resolved by the host.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Slot {
    /// What the slot is for: [`APPEARANCE_SLOT`], [`VISUALIZER_SLOT`], later others.
    pub slot: String,
    /// How to render [`payload`](Self::payload).
    pub kind: SlotKind,
    /// The installed item the slot shows.
    pub item: SlotItem,
    /// The resolved values, shaped by `kind`. Never the item's own manifest.
    pub payload: Value,
    /// The files the kind needs, fetched by hash. Empty for themes.
    #[serde(default)]
    pub files: Vec<SlotFile>,
}

impl Slot {
    /// The payload as `T`, when the slot's kind is `kind` and the payload reads as one.
    pub fn payload_as<T: DeserializeOwned>(&self, kind: &str) -> Option<T> {
        if self.kind.as_str() != kind {
            return None;
        }
        serde_json::from_value(self.payload.clone()).ok()
    }

    /// The payload of a `theme@1` slot.
    pub fn theme(&self) -> Option<ThemePayload> {
        self.payload_as(spk_format::THEME_KIND_V1)
    }
}

/// A slot's renderer and its major version, `<item type>@<major>` (`theme@1`). Any string
/// reads, so a host can send kinds an older device doesn't know; the device skips those.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SlotKind(String);

impl SlotKind {
    pub fn new(kind: impl Into<String>) -> Self {
        Self(kind.into())
    }

    /// `theme@1`.
    pub fn theme() -> Self {
        Self::new(spk_format::THEME_KIND_V1)
    }

    /// `visualizer@1`.
    pub fn visualizer() -> Self {
        Self::new(spk_format::VISUALIZER_KIND_V1)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The item type and major, or `None` for a kind not shaped `<type>@<major>`.
    pub fn parts(&self) -> Option<(&str, u32)> {
        spk_format::parse_item_kind(&self.0)
    }
}

impl SlotKind {
    /// The files this kind may carry, or `None` for a kind this build doesn't know. A host
    /// serves only files within them, and a device accepts only those.
    pub fn limits(&self) -> Option<&'static KindLimits> {
        match self.as_str() {
            spk_format::THEME_KIND_V1 => Some(&THEME_V1_LIMITS),
            spk_format::VISUALIZER_KIND_V1 => Some(&VISUALIZER_V1_LIMITS),
            _ => None,
        }
    }
}

/// The files one kind may carry: their media types and sizes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KindLimits {
    /// The media types its files may have, each with the largest one file of that type may
    /// be, in bytes.
    pub files: &'static [(&'static str, u64)],
    /// The largest all of one slot's files may be together, in bytes.
    pub max_slot_bytes: u64,
}

impl KindLimits {
    /// The largest a file of `media_type` may be, in bytes, or `None` when the kind takes no
    /// files of that type.
    pub fn max_file_bytes(&self, media_type: &str) -> Option<u64> {
        self.files
            .iter()
            .find(|(allowed, _)| *allowed == media_type)
            .map(|&(_, max)| max)
    }
}

/// A theme travels as its payload alone.
const THEME_V1_LIMITS: KindLimits = KindLimits {
    files: &[],
    max_slot_bytes: 0,
};

/// The largest a visualizer's script may be. Matches the visualizer sandbox's
/// `MAX_RENDERER_SOURCE_BYTES` (desktop's `visualizer/sandbox/resourceBudgets.ts`), which
/// refuses anything larger, so a device never downloads a script it can't run.
const MAX_VISUALIZER_SCRIPT_BYTES: u64 = 512 * 1024;

/// The largest a visualizer's image may be.
const MAX_VISUALIZER_IMAGE_BYTES: u64 = 16 * 1024 * 1024;

/// The largest a visualizer's video may be: room for about 20 s of 1080p.
const MAX_VISUALIZER_VIDEO_BYTES: u64 = 64 * 1024 * 1024;

/// A visualizer's entry scripts and the media its layers show (see `spk_format`'s visualizer
/// validation for the extensions a pack may hold).
const VISUALIZER_V1_LIMITS: KindLimits = KindLimits {
    files: &[
        ("text/javascript", MAX_VISUALIZER_SCRIPT_BYTES),
        ("image/png", MAX_VISUALIZER_IMAGE_BYTES),
        ("image/webp", MAX_VISUALIZER_IMAGE_BYTES),
        ("image/gif", MAX_VISUALIZER_IMAGE_BYTES),
        ("video/webm", MAX_VISUALIZER_VIDEO_BYTES),
        ("video/mp4", MAX_VISUALIZER_VIDEO_BYTES),
    ],
    max_slot_bytes: 128 * 1024 * 1024,
};

/// Why a slot's files are outside its kind's [`KindLimits`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LimitError {
    /// This build doesn't know the kind, so it knows no limits for it.
    UnknownKind,
    /// A file's media type isn't one the kind takes.
    MediaType { path: String },
    /// A file is larger than the kind takes.
    FileTooLarge { path: String },
    /// The slot's files are larger together than the kind takes.
    SlotTooLarge,
}

impl fmt::Display for LimitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LimitError::UnknownKind => f.write_str("unknown kind"),
            LimitError::MediaType { path } => write!(f, "{path}: media type not allowed"),
            LimitError::FileTooLarge { path } => write!(f, "{path}: file too large"),
            LimitError::SlotTooLarge => f.write_str("files too large together"),
        }
    }
}

impl std::error::Error for LimitError {}

impl Slot {
    /// Whether the slot's files are within its kind's [`KindLimits`].
    pub fn check_limits(&self) -> Result<(), LimitError> {
        let limits = self.kind.limits().ok_or(LimitError::UnknownKind)?;
        let mut total: u64 = 0;
        for file in &self.files {
            let Some(max_bytes) = limits.max_file_bytes(&file.media_type) else {
                return Err(LimitError::MediaType {
                    path: file.path.clone(),
                });
            };
            if file.size > max_bytes {
                return Err(LimitError::FileTooLarge {
                    path: file.path.clone(),
                });
            }
            total = total.saturating_add(file.size);
        }
        if total > limits.max_slot_bytes {
            return Err(LimitError::SlotTooLarge);
        }
        Ok(())
    }
}

impl fmt::Display for SlotKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// The installed item a slot shows, for display and cache keys.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlotItem {
    pub id: ItemId,
    /// The item's semver content version.
    pub version: String,
    /// Its display name.
    pub name: String,
}

/// An item's effective id, `publisherId.type.id`, the same one the registry and desktop use
/// (`spk_format::effective_item_id`), so a later per-device choice can name items the host
/// has installed.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ItemId(String);

impl ItemId {
    /// The effective id of an item from its manifest's parts.
    pub fn new(publisher_id: &str, item_type: &str, id: &str) -> Self {
        Self(spk_format::effective_item_id(publisher_id, item_type, id))
    }

    /// An effective id the host already holds, such as a built-in item's.
    pub fn from_effective(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ItemId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A file a slot needs, served by `GET /v1/files/{sha256}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlotFile {
    /// Where the item refers to it: a pack-relative path, never one on the host.
    pub path: String,
    pub sha256: FileHash,
    /// Its size in bytes. A device refuses a larger body.
    pub size: u64,
    /// Its media type, such as `text/javascript`.
    #[serde(rename = "type")]
    pub media_type: String,
}

/// A file's SHA-256, as 64 lowercase hex digits. Files travel by hash: a device checks each
/// on arrival and caches it for good.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct FileHash(String);

impl FileHash {
    /// The hash of `bytes`.
    pub fn of(bytes: &[u8]) -> Self {
        let mut hasher = FileHasher::new();
        hasher.update(bytes);
        hasher.finish()
    }

    /// Reads a hash as it appears in a URL or a cache file name. Only the canonical spelling,
    /// 64 lowercase hex digits, reads.
    pub fn parse(hex: &str) -> Option<Self> {
        let canonical =
            hex.len() == 64 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
        canonical.then(|| Self(hex.to_owned()))
    }

    /// Whether `bytes` are the file this hash names.
    pub fn matches(&self, bytes: &[u8]) -> bool {
        Self::of(bytes) == *self
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for FileHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Hashes a file as it arrives, in pieces, into the [`FileHash`] it should have.
#[derive(Debug, Clone, Default)]
pub struct FileHasher(Sha256);

impl FileHasher {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn update(&mut self, bytes: &[u8]) {
        self.0.update(bytes);
    }

    pub fn finish(self) -> FileHash {
        let digest = self.0.finalize();
        FileHash(digest.iter().map(|b| format!("{b:02x}")).collect())
    }
}

impl TryFrom<String> for FileHash {
    type Error = String;

    fn try_from(hex: String) -> Result<Self, Self::Error> {
        Self::parse(&hex).ok_or_else(|| format!("not a sha256: {hex:?}"))
    }
}

impl From<FileHash> for String {
    fn from(hash: FileHash) -> Self {
        hash.0
    }
}

/// The payload of a `theme@1` slot: the theme's authored colour tokens and its font id. Each
/// client derives the rest of the palette itself.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThemePayload {
    /// Authored colour tokens by name, such as `color-bg` → `#1a1c12`.
    pub tokens: BTreeMap<String, String>,
    /// One of `spk_format::THEME_FONT_IDS`. A device without it uses its default font.
    pub font: String,
}

/// What a device can render, sent in its hello ([`DeviceHello`](crate::DeviceHello)).
///
/// ```json
/// { "kinds": { "theme": [1], "visualizer": [1] }, "fonts": ["inter", "rubik"] }
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Capabilities {
    /// The majors the device renders, by item type.
    #[serde(default)]
    pub kinds: BTreeMap<String, BTreeSet<u32>>,
    /// The theme font ids the device has.
    #[serde(default)]
    pub fonts: BTreeSet<String>,
}

impl Capabilities {
    /// Whether the device renders `kind`.
    pub fn supports(&self, kind: &SlotKind) -> bool {
        kind.parts().is_some_and(|(item_type, major)| {
            self.kinds
                .get(item_type)
                .is_some_and(|majors| majors.contains(&major))
        })
    }

    /// Whether the device has the theme font `id`.
    pub fn has_font(&self, id: &str) -> bool {
        self.fonts.contains(id)
    }
}

/// The body of `PUT /v1/devices/self/customization/status`: how showing one revision went,
/// for the host's device page. Optional: a device that never sends one is assumed fine. It is
/// state, not an event: the latest one sent is what counts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomizationStatus {
    /// The revision the device is showing.
    pub revision: CustomizationRevision,
    pub slots: Vec<SlotStatus>,
}

/// How one slot went on a device.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlotStatus {
    pub slot: String,
    /// The item the host sent for the slot, when it sent one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<ItemId>,
    pub state: SlotState,
    /// A short reason for people, such as "visualizer stopped by watchdog".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// Where a slot stands on a device. A state this build doesn't know reads as
/// [`Unknown`](Self::Unknown).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SlotState {
    /// The device shows the host's item.
    Shown,
    /// The device shows its built-in item instead: an unknown kind, or files it couldn't get.
    Fallback,
    /// The item failed while it ran, and the device stopped it.
    Failed,
    #[serde(other)]
    Unknown,
}
