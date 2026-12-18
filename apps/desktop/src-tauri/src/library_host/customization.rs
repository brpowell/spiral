//! What the host shows on devices: the active theme and visualizer, as
//! slots ([`spiral_sync::Slot`]) and the files they name.
//!
//! Devices mirror the desktop's active items. [`DesktopCustomization`]
//! resolves them into slots when asked to [`refresh`](DesktopCustomization::refresh)
//! (at start and whenever the active items or the installed items change)
//! and keeps the result, so a request reads memory and never the disk.
//!
//! # Trust
//!
//! An item's author controls everything inside its folder: the manifest,
//! the paths it names and the files. The folder itself (where the scan
//! found it) and the host are trusted. So every file an item names is read
//! through [`item_file`], which:
//!
//! - refuses a path that isn't plain and relative: empty, `.` or `..`
//!   parts, an absolute or rooted path, a drive letter or any `:`, a
//!   backslash, NUL, a part ending in `.` or a space, or a Windows device
//!   name;
//! - walks the path a part at a time from the item folder with
//!   `symlink_metadata` and refuses any symlink on the way, the file
//!   included, and anything but a regular file at the end;
//! - checks that the canonical path is inside the canonical item folder.
//!   Both come from the filesystem itself, so case-insensitive volumes and
//!   Unicode normalization can't make them disagree; no request string is
//!   ever compared with a path;
//! - refuses anything but a regular file before opening it, so a FIFO or a
//!   device can't block or act on the open;
//! - treats any reparse point on Windows as a link (junctions and mount
//!   points among them);
//! - opens it without following a link (`O_NOFOLLOW | O_NONBLOCK`, or
//!   opening a reparse point as itself on Windows), so one swapped in after
//!   the walk fails; refuses it unless it is the file the walk saw (device
//!   and inode on Unix, the handle's final path on Windows); and refuses a
//!   file with other hard links, which could be one outside.
//!
//! A file is hashed as it is read, with its kind's per-type cap applied as
//! it streams. [`file`](CustomizationSource::file) only looks a hash up in
//! the map built here; it never builds a path from a request. host-api
//! hashes the file again before it serves it, so a file swapped after it
//! was resolved is refused then.
//!
//! An item that breaks any of this loses its slot, with a log line, and the
//! device shows its built-in item instead. Nothing here panics on bad input.

use serde_json::{Map, Value};
use spiral_host_api::{CustomizationFile, CustomizationSource, HostFuture};
use spiral_sync::{
    Capabilities, CustomizationResponse, CustomizationRevision, FileHash, FileHasher, ItemId, Slot,
    SlotFile, SlotItem, SlotKind, ThemePayload, APPEARANCE_SLOT, VISUALIZER_SLOT,
};
use std::collections::{BTreeMap, HashMap};
use std::fs::{File, Metadata};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::sync::watch;

/// The manifest a theme item keeps its tokens in.
const THEME_MANIFEST: &str = "theme.json";
/// The manifest a visualizer item keeps its layers in.
const VISUALIZER_MANIFEST: &str = "viz.json";
/// The most a manifest may be. The largest built-in one is under 1 KiB.
const MAX_MANIFEST_BYTES: u64 = 256 * 1024;

/// The layer fields every layer kind may have. Anything else in `viz.json`
/// stays home. Mirrors `VizSceneLayer` in
/// `src/components/visualizer/scene/types.ts`.
const LAYER_FIELDS: &[&str] = &[
    "id",
    "kind",
    "layout",
    "blend",
    "drive",
    "opacity",
    "scale",
    "translateX",
    "translateY",
    "rotation",
];

/// The fields only some layer kinds have: the file a layer names, and
/// whether a video loops.
fn kind_fields(kind: &str) -> &'static [&'static str] {
    match kind {
        "canvas" | "webgl" => &["entry"],
        "image" => &["asset"],
        "video" => &["asset", "loop"],
        _ => &[],
    }
}

/// The most layers a visualizer may have, and so the most files.
const MAX_LAYERS: usize = 64;

/// An installed item to show: where the scan found it and what it says it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveItem {
    /// `publisherId.type.id`.
    pub effective_id: String,
    pub version: String,
    pub name: String,
    /// The item's folder. Trusted; everything inside it is the author's.
    pub dir: PathBuf,
}

/// The desktop's active items, as a refresh reads them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ActiveItems {
    pub theme: Option<ActiveItem>,
    pub visualizer: Option<ActiveItem>,
}

/// Why an item's slot was dropped. Logged, never sent to a device.
#[derive(Debug)]
pub(crate) enum Refused {
    /// The item named a path that isn't plain and relative.
    Path(String),
    /// A symlink on the way to a file, or the file itself.
    Symlink(PathBuf),
    /// Not a regular file, outside the item folder, too large, or the wrong type.
    File(String),
    /// The manifest isn't what its kind needs.
    Manifest(String),
    Io(PathBuf, io::Error),
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Refused::Path(path) => write!(f, "{path:?} is not a plain relative path"),
            Refused::Symlink(path) => write!(f, "{} is a symlink", path.display()),
            Refused::File(reason) | Refused::Manifest(reason) => f.write_str(reason),
            Refused::Io(path, e) => write!(f, "{}: {e}", path.display()),
        }
    }
}

/// A file inside an item, opened and checked by [`item_file`].
pub(crate) struct ItemFile {
    /// Its canonical path.
    pub path: PathBuf,
    pub file: File,
    pub meta: Metadata,
}

/// Whether `relative` is a plain relative path: `/`-separated parts that
/// are each a real name on every platform the host runs on.
pub(crate) fn is_plain_relative_path(relative: &str) -> bool {
    if relative.is_empty() || relative.contains(['\0', '\\', ':']) || relative.starts_with('/') {
        return false;
    }
    relative.split('/').all(is_plain_name)
}

/// One part of a plain path. Windows ignores a trailing `.` or space and
/// opens a device for a reserved name, so those are refused everywhere.
fn is_plain_name(name: &str) -> bool {
    if name.is_empty() || name == "." || name == ".." {
        return false;
    }
    if name.ends_with('.') || name.ends_with(' ') || name.chars().any(char::is_control) {
        return false;
    }
    let stem = name.split('.').next().unwrap_or(name).trim_end();
    const RESERVED: &[&str] = &["con", "prn", "aux", "nul", "conin$", "conout$"];
    let lower = stem.to_ascii_lowercase();
    let numbered = ["com", "lpt"].iter().any(|prefix| {
        lower.strip_prefix(prefix).is_some_and(|rest| {
            rest.chars().count() == 1
                && rest
                    .chars()
                    .all(|c| c.is_ascii_digit() || matches!(c, '¹' | '²' | '³'))
        })
    });
    !(RESERVED.contains(&lower.as_str()) || numbered)
}

/// Opens `relative` inside the item folder `dir`, refusing anything that
/// leaves it or passes through a symlink. See the module docs.
pub(crate) fn item_file(dir: &Path, relative: &str) -> Result<ItemFile, Refused> {
    if !is_plain_relative_path(relative) {
        return Err(Refused::Path(relative.to_owned()));
    }
    let root = dir
        .canonicalize()
        .map_err(|e| Refused::Io(dir.to_owned(), e))?;
    let mut path = root.clone();
    let mut walked = None;
    for part in relative.split('/') {
        path.push(part);
        let meta = std::fs::symlink_metadata(&path).map_err(|e| Refused::Io(path.clone(), e))?;
        if is_link(&meta) {
            return Err(Refused::Symlink(path));
        }
        walked = Some(meta);
    }
    // Checked before the open: opening a FIFO or a device can block, or do
    // more than read.
    let walked = walked.ok_or_else(|| Refused::Path(relative.to_owned()))?;
    if !walked.file_type().is_file() {
        return Err(Refused::File(format!(
            "{} is not a regular file",
            path.display()
        )));
    }
    let canonical = path
        .canonicalize()
        .map_err(|e| Refused::Io(path.clone(), e))?;
    if !canonical.starts_with(&root) {
        return Err(Refused::File(format!(
            "{} is outside its item folder",
            path.display()
        )));
    }
    let file = open_no_follow(&canonical).map_err(|e| Refused::Io(canonical.clone(), e))?;
    let meta = file
        .metadata()
        .map_err(|e| Refused::Io(canonical.clone(), e))?;
    if is_link(&meta) {
        return Err(Refused::Symlink(canonical));
    }
    if !meta.is_file() {
        return Err(Refused::File(format!(
            "{} is not a regular file",
            canonical.display()
        )));
    }
    #[cfg(windows)]
    {
        // `std` gives no file id, so the handle says where it is: a folder on
        // the way swapped for a junction since the walk opens another file.
        let (opened, links) =
            windows_file::identity(&file).map_err(|e| Refused::Io(canonical.clone(), e))?;
        if opened != canonical {
            return Err(Refused::File(format!(
                "{} changed while it was opened",
                canonical.display()
            )));
        }
        // A hard link is another name for a file that may live outside the item.
        if links > 1 {
            return Err(Refused::File(format!(
                "{} has other hard links",
                canonical.display()
            )));
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        // A folder on the way swapped for a symlink between the walk and the
        // open would open another file: it must be the one the walk saw.
        if (meta.dev(), meta.ino()) != (walked.dev(), walked.ino()) {
            return Err(Refused::File(format!(
                "{} changed while it was opened",
                canonical.display()
            )));
        }
        // A hard link is another name for a file that may live outside the item.
        if meta.nlink() > 1 {
            return Err(Refused::File(format!(
                "{} has other hard links",
                canonical.display()
            )));
        }
    }
    Ok(ItemFile {
        path: canonical,
        file,
        meta,
    })
}

/// Whether `meta` is a link of any kind: a symlink, or on Windows any
/// reparse point (junctions and mount points among them, but also cloud
/// placeholders and the like, which an item has no need for).
fn is_link(meta: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return true;
        }
    }
    meta.file_type().is_symlink()
}

#[cfg(windows)]
mod windows_file {
    use std::ffi::OsString;
    use std::fs::File;
    use std::io;
    use std::os::windows::ffi::OsStringExt;
    use std::os::windows::io::AsRawHandle;
    use std::path::PathBuf;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::Storage::FileSystem::{
        GetFileInformationByHandle, GetFinalPathNameByHandleW, BY_HANDLE_FILE_INFORMATION,
        FILE_NAME_NORMALIZED,
    };

    /// Where an open file is, in the form `canonicalize` gives
    /// (`\\?\C:\...`), and how many names it has.
    pub(super) fn identity(file: &File) -> io::Result<(PathBuf, u32)> {
        let handle = HANDLE(file.as_raw_handle());
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: `handle` is open for as long as `file` is borrowed, and
        // `info` is a valid place for the call to write.
        unsafe { GetFileInformationByHandle(handle, &mut info) }.map_err(io::Error::other)?;
        let mut buf = vec![0u16; 512];
        loop {
            // SAFETY: as above; the call writes at most `buf.len()` units.
            let n = unsafe { GetFinalPathNameByHandleW(handle, &mut buf, FILE_NAME_NORMALIZED) }
                as usize;
            if n == 0 {
                return Err(io::Error::last_os_error());
            }
            if n < buf.len() {
                buf.truncate(n);
                break;
            }
            // Too small: `n` is the size it needs, its NUL included.
            buf.resize(n + 1, 0);
        }
        Ok((
            PathBuf::from(OsString::from_wide(&buf)),
            info.nNumberOfLinks,
        ))
    }
}

/// Opens `path` for reading, failing if its last part became a symlink
/// since it was checked.
fn open_no_follow(path: &Path) -> io::Result<File> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // Non-blocking too, so a FIFO swapped in after the walk can't hang the
        // open; the type check after it refuses one.
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_FLAG_OPEN_REPARSE_POINT: open a reparse point itself, which
        // then fails the link check, instead of what it points to.
        options.custom_flags(0x0020_0000);
    }
    options.open(path)
}

/// Reads all of a file of at most `cap` bytes.
fn read_capped(mut item: ItemFile, cap: u64) -> Result<Vec<u8>, Refused> {
    if item.meta.len() > cap {
        return Err(Refused::File(format!(
            "{} is over {cap} bytes",
            item.path.display()
        )));
    }
    let mut bytes = Vec::new();
    (&mut item.file)
        .take(cap + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| Refused::Io(item.path.clone(), e))?;
    if bytes.len() as u64 > cap {
        return Err(Refused::File(format!(
            "{} is over {cap} bytes",
            item.path.display()
        )));
    }
    Ok(bytes)
}

/// A file's hash and size, read in pieces and stopped past `cap`.
fn hash_capped(mut item: ItemFile, cap: u64) -> Result<(FileHash, u64), Refused> {
    if item.meta.len() > cap {
        return Err(Refused::File(format!(
            "{} is over its kind's {cap} bytes",
            item.path.display()
        )));
    }
    let mut hasher = FileHasher::new();
    let mut size: u64 = 0;
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = item
            .file
            .read(&mut buf)
            .map_err(|e| Refused::Io(item.path.clone(), e))?;
        if n == 0 {
            break;
        }
        size += n as u64;
        if size > cap {
            return Err(Refused::File(format!(
                "{} is over its kind's {cap} bytes",
                item.path.display()
            )));
        }
        hasher.update(&buf[..n]);
    }
    Ok((hasher.finish(), size))
}

/// Remembers hashes by file, so a refresh only re-reads files that changed.
/// A stale entry is harmless: host-api hashes a file again before serving
/// it, and refuses it if the hash moved.
#[derive(Default)]
struct HashCache(HashMap<PathBuf, (u64, Option<SystemTime>, FileHash)>);

impl HashCache {
    fn hash(&mut self, item: ItemFile, cap: u64) -> Result<(FileHash, u64), Refused> {
        let len = item.meta.len();
        let modified = item.meta.modified().ok();
        if let Some((cached_len, cached_modified, hash)) = self.0.get(&item.path) {
            if *cached_len == len && modified.is_some() && *cached_modified == modified {
                return Ok((hash.clone(), len));
            }
        }
        let path = item.path.clone();
        let (hash, size) = hash_capped(item, cap)?;
        self.0.insert(path, (size, modified, hash.clone()));
        Ok((hash, size))
    }
}

/// Slots, and where each file they name is kept.
#[derive(Debug, Default, Clone, PartialEq)]
struct Resolved {
    slots: Vec<Slot>,
    files: HashMap<FileHash, CustomizationFile>,
}

fn slot_item(item: &ActiveItem) -> SlotItem {
    SlotItem {
        id: ItemId::from_effective(item.effective_id.clone()),
        version: item.version.clone(),
        name: item.name.clone(),
    }
}

fn read_manifest(dir: &Path, name: &str) -> Result<Map<String, Value>, Refused> {
    let bytes = read_capped(item_file(dir, name)?, MAX_MANIFEST_BYTES)?;
    let text = std::str::from_utf8(&bytes)
        .map_err(|_| Refused::Manifest(format!("{name} is not UTF-8")))?;
    match serde_json::from_str(text.strip_prefix('\u{feff}').unwrap_or(text)) {
        Ok(Value::Object(object)) => Ok(object),
        Ok(_) => Err(Refused::Manifest(format!("{name} is not a JSON object"))),
        Err(e) => Err(Refused::Manifest(format!("{name}: {e}"))),
    }
}

/// The appearance slot: the theme's authored colour tokens and its font id.
fn theme_slot(item: &ActiveItem) -> Result<Slot, Refused> {
    let manifest = read_manifest(&item.dir, THEME_MANIFEST)?;
    let tokens: BTreeMap<&str, &str> = manifest
        .get("tokens")
        .and_then(Value::as_object)
        .map(|tokens| {
            tokens
                .iter()
                .filter_map(|(k, v)| Some((k.as_str(), v.as_str()?)))
                .collect()
        })
        .unwrap_or_default();
    let colors: BTreeMap<String, String> = spk_format::THEME_COLOR_TOKEN_KEYS
        .iter()
        .filter_map(|key| Some(((*key).to_owned(), tokens.get(key)?.trim().to_owned())))
        .collect();
    // The same check every client makes before it derives a palette.
    let parsed = spiral_appearance::ThemeTokens::from_pairs(
        colors.iter().map(|(k, v)| (k.as_str(), v.as_str())),
    )
    .map_err(|e| Refused::Manifest(format!("{THEME_MANIFEST} tokens: {e}")))?;
    spiral_appearance::derive(&parsed)
        .map_err(|e| Refused::Manifest(format!("{THEME_MANIFEST} tokens: {e}")))?;
    let font = tokens
        .get("font-ui")
        .map(|font| font.trim())
        .filter(|font| spk_format::THEME_FONT_IDS.contains(font))
        .unwrap_or(spk_format::THEME_FONT_IDS[0])
        .to_owned();
    let payload = serde_json::to_value(ThemePayload {
        tokens: colors,
        font,
    })
    .map_err(|e| Refused::Manifest(e.to_string()))?;
    Ok(Slot {
        slot: APPEARANCE_SLOT.to_owned(),
        kind: SlotKind::theme(),
        item: slot_item(item),
        payload,
        files: Vec::new(),
    })
}

/// The media type a layer's file is served as, from what the layer is and
/// the file's extension. `None` for anything a device doesn't take.
fn layer_media_type(kind: &str, path: &str) -> Option<&'static str> {
    let ext = path.rsplit_once('.')?.1.to_ascii_lowercase();
    match (kind, ext.as_str()) {
        ("canvas" | "webgl", "js") => Some("text/javascript"),
        ("image", "png") => Some("image/png"),
        ("image", "webp") => Some("image/webp"),
        ("image", "gif") => Some("image/gif"),
        ("video", "webm") => Some("video/webm"),
        ("video", "mp4") => Some("video/mp4"),
        _ => None,
    }
}

/// The visualizer slot: its layers, cleaned of anything a device doesn't
/// read, and the entry scripts and media they name, by hash.
fn visualizer_slot(
    item: &ActiveItem,
    hashes: &mut HashCache,
) -> Result<(Slot, Vec<(FileHash, CustomizationFile)>), Refused> {
    let kind = SlotKind::visualizer();
    let limits = kind
        .limits()
        .ok_or_else(|| Refused::Manifest("visualizer@1 has no limits".into()))?;
    let manifest = read_manifest(&item.dir, VISUALIZER_MANIFEST)?;
    let layers = match manifest.get("children") {
        Some(Value::Array(layers)) if !layers.is_empty() => layers,
        _ => {
            return Err(Refused::Manifest(format!(
                "{VISUALIZER_MANIFEST} has no layers"
            )))
        }
    };
    if layers.len() > MAX_LAYERS {
        return Err(Refused::Manifest(format!(
            "{VISUALIZER_MANIFEST} has {} layers, over {MAX_LAYERS}",
            layers.len()
        )));
    }
    // Bytes of the files so far, held under the slot's cap as they are read.
    let mut total: u64 = 0;
    let mut children = Vec::with_capacity(layers.len());
    let mut files: Vec<SlotFile> = Vec::new();
    let mut served: Vec<(FileHash, CustomizationFile)> = Vec::new();
    for (index, layer) in layers.iter().enumerate() {
        let layer = layer
            .as_object()
            .ok_or_else(|| Refused::Manifest(format!("layer {index} is not an object")))?;
        let layer_kind = layer
            .get("kind")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let (field, path) = match layer_kind {
            "canvas" | "webgl" => ("entry", layer.get("entry")),
            "image" | "video" => ("asset", layer.get("asset")),
            other => {
                return Err(Refused::Manifest(format!(
                    "layer {index} has kind {other:?}"
                )))
            }
        };
        let path = path.and_then(Value::as_str).ok_or_else(|| {
            Refused::Manifest(format!("layer {index} ({layer_kind}) has no {field}"))
        })?;
        // The pack format's own rules first: an entry is a script beside the
        // manifest, an asset sits under `assets/`.
        let shaped = match field {
            "entry" => spk_format::is_safe_pack_relative_js(path),
            _ => spk_format::is_safe_media_asset_path(path),
        };
        if !shaped || !is_plain_relative_path(path) {
            return Err(Refused::Path(path.to_owned()));
        }
        let media_type = layer_media_type(layer_kind, path).ok_or_else(|| {
            Refused::File(format!("layer {index}: {path:?} isn't a {layer_kind} file"))
        })?;
        let cap = limits
            .max_file_bytes(media_type)
            .ok_or_else(|| Refused::File(format!("layer {index}: {media_type} isn't allowed")))?;
        if !files.iter().any(|file| file.path == path) {
            let opened = item_file(&item.dir, path)?;
            let local = opened.path.clone();
            // The slot's room left, checked before any byte is read and held
            // as the read's cap.
            let left = limits.max_slot_bytes.saturating_sub(total);
            if opened.meta.len() > left {
                return Err(Refused::File(format!(
                    "{path:?} takes the slot over its {} bytes",
                    limits.max_slot_bytes
                )));
            }
            let (sha256, size) = hashes.hash(opened, cap.min(left))?;
            total += size;
            files.push(SlotFile {
                path: path.to_owned(),
                sha256: sha256.clone(),
                size,
                media_type: media_type.to_owned(),
            });
            served.push((
                sha256,
                CustomizationFile::new(local, kind.clone(), media_type),
            ));
        }
        // Only the fields of this layer's kind. A device finds files by hash
        // in `files`, never by a layer's path.
        let own = kind_fields(layer_kind);
        let cleaned: Map<String, Value> = layer
            .iter()
            .filter(|(key, _)| LAYER_FIELDS.contains(&key.as_str()) || own.contains(&key.as_str()))
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect();
        children.push(Value::Object(cleaned));
    }
    let slot = Slot {
        slot: VISUALIZER_SLOT.to_owned(),
        kind,
        item: slot_item(item),
        payload: serde_json::json!({ "children": children }),
        files,
    };
    slot.check_limits()
        .map_err(|e| Refused::File(format!("{e:?}")))?;
    Ok((slot, served))
}

/// Resolves `active` into slots, dropping (and logging) any that fail.
fn resolve(active: &ActiveItems, hashes: &mut HashCache) -> Resolved {
    let mut resolved = Resolved::default();
    if let Some(item) = &active.theme {
        match theme_slot(item) {
            Ok(slot) => resolved.slots.push(slot),
            Err(e) => log_dropped(APPEARANCE_SLOT, item, &e),
        }
    }
    if let Some(item) = &active.visualizer {
        match visualizer_slot(item, hashes) {
            Ok((slot, files)) => {
                resolved.slots.push(slot);
                resolved.files.extend(files);
            }
            Err(e) => log_dropped(VISUALIZER_SLOT, item, &e),
        }
    }
    resolved
}

fn log_dropped(slot: &str, item: &ActiveItem, reason: &Refused) {
    eprintln!(
        "library host: not showing {} on devices ({slot} slot): {reason}",
        item.effective_id
    );
}

/// A revision past `previous`, and past any a host before this one handed
/// out: milliseconds since 1970, unless the clock is behind `previous`.
fn next_revision(previous: Option<CustomizationRevision>) -> CustomizationRevision {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0);
    let after = previous.map_or(1, |previous| previous.0.saturating_add(1));
    CustomizationRevision(now.max(after))
}

/// The app's active theme and visualizer, as its settings name them (or the
/// default ones when those are gone), from the item scan.
pub fn app_active_items(app: &tauri::AppHandle) -> ActiveItems {
    if let Err(e) = crate::packs::ensure_packs_ready(app) {
        eprintln!("library host: item setup: {e}");
    }
    let settings = crate::settings::read_settings(app);
    let pick = |item_type: &str, stored: &str, default: &str| {
        let scan = crate::packs::scan_contributions_of_type(app, item_type);
        let find = |id: &str| scan.contributions.iter().find(|c| c.effective_id == id);
        find(stored).or_else(|| find(default)).map(|c| ActiveItem {
            effective_id: c.effective_id.clone(),
            version: c.version.clone(),
            name: c.name.clone(),
            dir: c.contribution_dir.clone(),
        })
    };
    ActiveItems {
        theme: pick(
            "theme",
            &settings.active_theme,
            crate::settings::DEFAULT_THEME_ID,
        ),
        visualizer: pick(
            "visualizer",
            &settings.active_visualizer,
            crate::settings::DEFAULT_VISUALIZER_ID,
        ),
    }
}

/// Reads the desktop's active items. The app's reads its settings and its
/// item scan; tests hand them over.
pub type ActiveItemsReader = dyn Fn() -> ActiveItems + Send + Sync;

struct State {
    resolved: Resolved,
    hashes: HashCache,
}

/// The desktop's [`CustomizationSource`]. See the module docs.
pub struct DesktopCustomization {
    read_active: Box<ActiveItemsReader>,
    /// Taken for a whole refresh, so two never interleave.
    state: Mutex<State>,
    /// Read by requests; replaced whole, with its revision, at the end of a
    /// refresh, so a response never pairs slots with another revision.
    current: Mutex<Arc<(CustomizationRevision, Resolved)>>,
    revisions: watch::Sender<CustomizationRevision>,
}

impl DesktopCustomization {
    /// A source that reads the active items with `read_active`. Nothing is
    /// resolved until the first [`refresh`](Self::refresh).
    pub fn new(read_active: impl Fn() -> ActiveItems + Send + Sync + 'static) -> Self {
        let first = next_revision(None);
        let (revisions, _) = watch::channel(first);
        DesktopCustomization {
            read_active: Box::new(read_active),
            state: Mutex::new(State {
                resolved: Resolved::default(),
                hashes: HashCache::default(),
            }),
            current: Mutex::new(Arc::new((first, Resolved::default()))),
            revisions,
        }
    }

    /// Resolves the active items again. Moves the revision on, and so tells
    /// subscribed devices, only if a slot changed. Reads and hashes files:
    /// call it off the async runtime.
    pub fn refresh(&self) {
        let mut state = lock(&self.state);
        // Read under the lock, so a slow refresh can't land after a newer one.
        let active = (self.read_active)();
        let State { resolved, hashes } = &mut *state;
        let next = resolve(&active, hashes);
        // Keep hashes of files in the active items, including those of a slot
        // refused this time, so the next refresh doesn't read them all again.
        let dirs: Vec<PathBuf> = [&active.theme, &active.visualizer]
            .into_iter()
            .flatten()
            .filter_map(|item| item.dir.canonicalize().ok())
            .collect();
        hashes
            .0
            .retain(|path, _| dirs.iter().any(|dir| path.starts_with(dir)));
        if next == *resolved {
            return;
        }
        let revision = next_revision(Some(*self.revisions.borrow()));
        *resolved = next.clone();
        *lock(&self.current) = Arc::new((revision, next));
        self.revisions.send_replace(revision);
    }

    fn current(&self) -> Arc<(CustomizationRevision, Resolved)> {
        Arc::clone(&lock(&self.current))
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// The router's handle on a [`DesktopCustomization`] the app also keeps.
#[derive(Clone)]
pub struct SharedCustomization(pub Arc<DesktopCustomization>);

impl CustomizationSource for SharedCustomization {
    fn customization<'a>(
        &'a self,
        _capabilities: &'a Capabilities,
    ) -> HostFuture<'a, CustomizationResponse> {
        // Both kinds are v1 and devices fall back to built-in items, so every
        // device gets the same slots; host-api drops what one can't render.
        Box::pin(async move {
            let current = self.0.current();
            let (revision, resolved) = &*current;
            Ok(CustomizationResponse {
                revision: *revision,
                slots: resolved.slots.clone(),
            })
        })
    }

    fn revisions(&self) -> watch::Receiver<CustomizationRevision> {
        self.0.revisions.subscribe()
    }

    fn file<'a>(&'a self, sha256: &'a FileHash) -> HostFuture<'a, Option<CustomizationFile>> {
        Box::pin(async move { Ok(self.0.current().1.files.get(sha256).cloned()) })
    }
}

#[cfg(test)]
mod tests;
