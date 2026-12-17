//! The device's customization cache: what the host last said to show, and
//! the files it needs, kept so the app can apply them at launch before it
//! connects.
//!
//! The app fetches over its own transport (it owns the pinned TLS) and hands
//! the bytes here; Rust decides what is shown and what is kept. Nothing from
//! the host is trusted beyond these checks:
//!
//! - A slot is kept only if this device renders its kind and its files are
//!   within the kind's limits ([`Slot::check_limits`]), whatever the host
//!   filtered.
//! - Files are stored under their verified SHA-256 alone. A slot's `path` is
//!   kept as metadata and never touches the disk.
//! - A download streams into a temp file in the cache while it is hashed,
//!   and stops as soon as it passes the size the slot declared (which is
//!   within its kind's cap), whatever the transport said its length was.
//!   It is synced and renamed into place only if its size and hash match;
//!   anything else deletes it.
//! - Only files the current response or the slots on show name are kept,
//!   within [`MAX_CACHE_BYTES`] in all.
//!
//! On disk, in the cache folder: `customization.json` (the latest response
//! and the slots on show), `files/<sha256>`, and `tmp/` for downloads in
//! progress, emptied at open. One cache object per folder.

use crate::SpiralError;
use serde::{Deserialize, Serialize};
use spiral_sync::{
    Capabilities, CustomizationResponse, CustomizationRevision, FileHash, FileHasher, Slot,
    SlotFile,
};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

/// The most the cache holds on disk, finished files and downloads in
/// progress together: two full slots of the latest response and two of
/// those on show.
pub const MAX_CACHE_BYTES: u64 = 512 * 1024 * 1024;

const STATE_FILE: &str = "customization.json";
const FILES_DIR: &str = "files";
const TMP_DIR: &str = "tmp";

/// The customization kinds and fonts this app renders, as its hello sends
/// them (`capabilities`).
#[derive(Debug, Clone, PartialEq, Eq, Default, uniffi::Record)]
pub struct DeviceCapabilities {
    /// The majors it renders, by item type: `theme` → `[1]`.
    pub kinds: HashMap<String, Vec<u32>>,
    /// The theme font ids it has.
    pub fonts: Vec<String>,
}

impl From<&DeviceCapabilities> for Capabilities {
    fn from(c: &DeviceCapabilities) -> Self {
        Capabilities {
            kinds: c
                .kinds
                .iter()
                .map(|(kind, majors)| (kind.clone(), majors.iter().copied().collect()))
                .collect(),
            fonts: c.fonts.iter().cloned().collect(),
        }
    }
}

/// The `capabilities` field of the hello (`PUT /v1/devices/self`), as JSON.
#[uniffi::export]
pub fn capabilities_json(capabilities: DeviceCapabilities) -> String {
    serde_json::to_string(&Capabilities::from(&capabilities)).expect("capabilities serialize")
}

/// A slot the app should show now, with its files in the cache.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CachedSlot {
    /// What it is for: `appearance`, `visualizer`.
    pub slot: String,
    /// Its renderer and major: `theme@1`.
    pub kind: String,
    /// The revision it came in.
    pub revision: u64,
    pub item_id: String,
    pub item_version: String,
    pub item_name: String,
    /// The resolved values, shaped by `kind`, as JSON.
    pub payload_json: String,
    pub files: Vec<CachedFile>,
}

/// A file of a slot on show, in the cache.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CachedFile {
    /// Where the item refers to it. A name only: it never leads to a file.
    pub path: String,
    pub sha256: String,
    pub size: u64,
    pub media_type: String,
    /// Where it is, in the cache's `files` folder.
    pub local_path: String,
}

/// A file the latest response names that the cache doesn't hold yet. Fetch
/// `GET /v1/files/{sha256}` and stream it into
/// [`CustomizationCache::begin_download`].
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct WantedFile {
    pub sha256: String,
    pub size: u64,
    pub media_type: String,
}

/// What the cache holds.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CustomizationState {
    /// The revision of the latest response stored. `None` before the first.
    /// A live notice for this revision needs no fetch.
    pub revision: Option<u64>,
    /// What to show: each slot of the latest response whose files are all
    /// here, or else the one shown before for that slot while its files
    /// download. A slot not here shows the built-in item.
    pub slots: Vec<CachedSlot>,
    /// Files still to download for the latest response.
    pub missing: Vec<WantedFile>,
}

/// What `customization.json` holds.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Stored {
    /// The latest response, as filtered.
    latest: Option<CustomizationResponse>,
    /// The slots on show, each with the revision it came in.
    shown: Vec<Shown>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Shown {
    revision: CustomizationRevision,
    slot: Slot,
}

struct Inner {
    dir: PathBuf,
    capabilities: Capabilities,
    state: Mutex<State>,
    /// Names temp files apart.
    next_download: AtomicU64,
}

struct State {
    stored: Stored,
    /// Downloads in progress: their id and the bytes they may still take.
    reserved: HashMap<u64, u64>,
}

/// The device's customization cache. Safe to call from any thread or Swift
/// task; calls take turns.
#[derive(uniffi::Object)]
pub struct CustomizationCache {
    inner: Arc<Inner>,
}

#[uniffi::export]
impl CustomizationCache {
    /// Opens the cache in `dir`, creating it if needed, for an app that
    /// renders `capabilities`. What it held is filtered again for them, so
    /// an app that lost a kind drops its slots. Downloads left unfinished
    /// are deleted, and so are files nothing names or whose size is wrong.
    #[uniffi::constructor]
    pub fn open(
        dir: String,
        capabilities: DeviceCapabilities,
    ) -> Result<Arc<CustomizationCache>, SpiralError> {
        let dir = PathBuf::from(dir);
        fs::create_dir_all(dir.join(FILES_DIR)).map_err(io_error)?;
        let tmp = dir.join(TMP_DIR);
        match fs::remove_dir_all(&tmp) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(io_error(e)),
        }
        fs::create_dir_all(&tmp).map_err(io_error)?;
        let capabilities = Capabilities::from(&capabilities);
        // A file that doesn't read is a cache to start again, not an error.
        let stored: Stored = fs::read(dir.join(STATE_FILE))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        let stored = Stored {
            latest: stored
                .latest
                .map(|latest| renderable(latest, &capabilities)),
            shown: stored
                .shown
                .into_iter()
                .filter(|shown| keeps(&shown.slot, &capabilities))
                .collect(),
        };
        let inner = Arc::new(Inner {
            dir,
            capabilities,
            state: Mutex::new(State {
                stored,
                reserved: HashMap::new(),
            }),
            next_download: AtomicU64::new(0),
        });
        {
            let mut state = inner.state();
            inner.settle(&mut state)?;
        }
        Ok(Arc::new(CustomizationCache { inner }))
    }

    /// What the cache holds now.
    pub fn state(&self) -> CustomizationState {
        let state = self.inner.state();
        self.inner.describe(&state)
    }

    /// Stores the body of `GET /v1/customization`. Slots this app can't
    /// render, or whose files break their kind's limits, are dropped; a slot
    /// that doesn't read at all is dropped on its own. Files no slot names
    /// any more are deleted.
    pub fn store_response_json(&self, json: Vec<u8>) -> Result<CustomizationState, SpiralError> {
        let response: CustomizationResponse =
            serde_json::from_slice(&json).map_err(|e| SpiralError::InvalidResponse {
                message: e.to_string(),
            })?;
        let response = renderable(response, &self.inner.capabilities);
        let mut state = self.inner.state();
        state.stored.latest = Some(response);
        self.inner.settle(&mut state)?;
        Ok(self.inner.describe(&state))
    }

    /// Starts storing the file with this hash, which the latest response
    /// must name. Hand it the body as it arrives, then finish it.
    pub fn begin_download(&self, sha256: String) -> Result<Arc<FileDownload>, SpiralError> {
        let not_wanted = || SpiralError::FileNotWanted {
            sha256: sha256.clone(),
        };
        let hash = FileHash::parse(&sha256).ok_or_else(not_wanted)?;
        let mut state = self.inner.state();
        let size = state
            .stored
            .latest
            .as_ref()
            .and_then(|latest| declared(latest.slots.iter(), &hash))
            .map(|file| file.size)
            .ok_or_else(not_wanted)?;
        let held = self.inner.bytes_held()?;
        let reserved: u64 = state.reserved.values().sum();
        if held.saturating_add(reserved).saturating_add(size) > MAX_CACHE_BYTES {
            return Err(SpiralError::CacheFull);
        }
        let id = self.inner.next_download.fetch_add(1, Ordering::Relaxed);
        let temp = self.inner.dir.join(TMP_DIR).join(format!("{hash}.{id}"));
        let file = File::create(&temp).map_err(io_error)?;
        state.reserved.insert(id, size);
        Ok(Arc::new(FileDownload {
            cache: Arc::clone(&self.inner),
            id,
            hash,
            size,
            temp,
            progress: Mutex::new(Some(Progress {
                file,
                hasher: FileHasher::new(),
                written: 0,
            })),
        }))
    }
}

/// One file arriving into the cache. Dropped unfinished, it is deleted.
#[derive(uniffi::Object)]
pub struct FileDownload {
    cache: Arc<Inner>,
    id: u64,
    hash: FileHash,
    /// What the slot declared, within its kind's cap.
    size: u64,
    temp: PathBuf,
    /// `None` once finished, cancelled or refused.
    progress: Mutex<Option<Progress>>,
}

struct Progress {
    file: File,
    hasher: FileHasher,
    written: u64,
}

#[uniffi::export]
impl FileDownload {
    /// The next piece of the body. More than the slot declared stops the
    /// download and deletes it, whatever the transport said the length was.
    pub fn write(&self, chunk: Vec<u8>) -> Result<(), SpiralError> {
        let mut progress = self.progress();
        let Some(p) = progress.as_mut() else {
            return Err(self.rejected("the download is over"));
        };
        let written = p.written.saturating_add(chunk.len() as u64);
        if written > self.size {
            *progress = None;
            self.discard();
            return Err(self.rejected(&format!(
                "more than the {} bytes the slot declared",
                self.size
            )));
        }
        if let Err(e) = p.file.write_all(&chunk) {
            *progress = None;
            self.discard();
            return Err(io_error(e));
        }
        p.hasher.update(&chunk);
        p.written = written;
        Ok(())
    }

    /// Ends the download: keeps the file if its size and hash are the
    /// slot's, and deletes it otherwise. Returns what the cache holds now.
    pub fn finish(&self) -> Result<CustomizationState, SpiralError> {
        let Some(p) = self.progress().take() else {
            return Err(self.rejected("the download is over"));
        };
        let Progress {
            file,
            hasher,
            written,
        } = p;
        if written != self.size {
            drop(file);
            self.discard();
            return Err(self.rejected(&format!("{written} bytes, the slot declared {}", self.size)));
        }
        if hasher.finish() != self.hash {
            drop(file);
            self.discard();
            return Err(self.rejected("its hash isn't its name"));
        }
        if let Err(e) = file.sync_all() {
            drop(file);
            self.discard();
            return Err(io_error(e));
        }
        drop(file);
        let mut state = self.cache.state();
        state.reserved.remove(&self.id);
        let kept = self.cache.dir.join(FILES_DIR).join(self.hash.as_str());
        if let Err(e) = fs::rename(&self.temp, &kept) {
            let _ = fs::remove_file(&self.temp);
            return Err(io_error(e));
        }
        sync_dir(&self.cache.dir.join(FILES_DIR));
        // Deletes it again if the latest response moved on meanwhile.
        self.cache.settle(&mut state)?;
        Ok(self.cache.describe(&state))
    }

    /// Stops the download and deletes what arrived.
    pub fn cancel(&self) {
        if self.progress().take().is_some() {
            self.discard();
        }
    }
}

impl FileDownload {
    fn progress(&self) -> MutexGuard<'_, Option<Progress>> {
        self.progress.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Deletes the temp file and gives back its room.
    fn discard(&self) {
        let _ = fs::remove_file(&self.temp);
        self.cache.state().reserved.remove(&self.id);
    }

    fn rejected(&self, reason: &str) -> SpiralError {
        SpiralError::FileRejected {
            sha256: self.hash.to_string(),
            reason: reason.to_owned(),
        }
    }
}

impl Drop for FileDownload {
    fn drop(&mut self) {
        if self.progress().take().is_some() {
            self.discard();
        }
    }
}

impl CustomizationCache {
    /// The slot named `slot` on show, if any.
    pub(crate) fn shown_slot(&self, slot: &str) -> Option<Slot> {
        let state = self.inner.state();
        state
            .stored
            .shown
            .iter()
            .find(|shown| shown.slot.slot == slot)
            .map(|shown| shown.slot.clone())
    }

    /// What this app renders.
    pub(crate) fn capabilities(&self) -> &Capabilities {
        &self.inner.capabilities
    }
}

impl Inner {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn file_path(&self, hash: &FileHash) -> PathBuf {
        self.dir.join(FILES_DIR).join(hash.as_str())
    }

    /// Whether every file of `slot` is in the cache.
    ///
    /// This checks sizes only, never re-hashes. A file reaches `files/` only
    /// through `finish()`, after its size and hash matched, by fsync and
    /// rename. The folder is app-private, and the threat is a pack author,
    /// not someone with local access. Hashing up to `MAX_CACHE_BYTES` at
    /// every launch would cost more than it guards.
    fn complete(&self, slot: &Slot) -> bool {
        slot.files.iter().all(|file| {
            fs::metadata(self.file_path(&file.sha256))
                .is_ok_and(|meta| meta.is_file() && meta.len() == file.size)
        })
    }

    /// Works out the slots on show, saves them, and deletes every file
    /// nothing names.
    fn settle(&self, state: &mut State) -> Result<(), SpiralError> {
        let stored = &mut state.stored;
        let previous: BTreeMap<String, Shown> = std::mem::take(&mut stored.shown)
            .into_iter()
            .map(|shown| (shown.slot.slot.clone(), shown))
            .collect();
        let Some(latest) = &stored.latest else {
            // Nothing from the host yet: what was on show stays.
            stored.shown = previous.into_values().collect();
            return self.forget_unnamed(stored);
        };
        for slot in &latest.slots {
            if self.complete(slot) {
                stored.shown.push(Shown {
                    revision: latest.revision,
                    slot: slot.clone(),
                });
            } else if let Some(before) = previous.get(&slot.slot) {
                // The one shown before stays while the new one downloads.
                if self.complete(&before.slot) {
                    stored.shown.push(before.clone());
                }
            }
        }
        self.forget_unnamed(stored)
    }

    /// Saves `stored` and deletes every file it doesn't name.
    fn forget_unnamed(&self, stored: &Stored) -> Result<(), SpiralError> {
        self.save(stored)?;
        let named: BTreeSet<&str> = stored
            .latest
            .iter()
            .flat_map(|latest| latest.slots.iter())
            .chain(stored.shown.iter().map(|shown| &shown.slot))
            .flat_map(|slot| slot.files.iter().map(|file| file.sha256.as_str()))
            .collect();
        let files = fs::read_dir(self.dir.join(FILES_DIR)).map_err(io_error)?;
        for entry in files {
            let entry = entry.map_err(io_error)?;
            let name = entry.file_name();
            let keep = name.to_str().is_some_and(|name| named.contains(name))
                && entry.file_type().is_ok_and(|t| t.is_file());
            if !keep {
                let path = entry.path();
                let removed = if entry.file_type().is_ok_and(|t| t.is_dir()) {
                    fs::remove_dir_all(&path)
                } else {
                    fs::remove_file(&path)
                };
                if let Err(e) = removed {
                    if e.kind() != io::ErrorKind::NotFound {
                        return Err(io_error(e));
                    }
                }
            }
        }
        // A file of the wrong size is no use to any slot.
        for slot in stored
            .latest
            .iter()
            .flat_map(|latest| latest.slots.iter())
            .chain(stored.shown.iter().map(|shown| &shown.slot))
        {
            for file in &slot.files {
                let path = self.file_path(&file.sha256);
                if fs::metadata(&path).is_ok_and(|meta| meta.len() != file.size) {
                    let _ = fs::remove_file(&path);
                }
            }
        }
        Ok(())
    }

    /// Writes `customization.json` whole, or not at all.
    fn save(&self, stored: &Stored) -> Result<(), SpiralError> {
        let json = serde_json::to_vec(stored).expect("the cache state serializes");
        let temp = self.dir.join(TMP_DIR).join(STATE_FILE);
        let mut file = File::create(&temp).map_err(io_error)?;
        file.write_all(&json).map_err(io_error)?;
        file.sync_all().map_err(io_error)?;
        drop(file);
        fs::rename(&temp, self.dir.join(STATE_FILE)).map_err(io_error)?;
        sync_dir(&self.dir);
        Ok(())
    }

    /// The bytes of finished files in the cache.
    fn bytes_held(&self) -> Result<u64, SpiralError> {
        let mut total: u64 = 0;
        for entry in fs::read_dir(self.dir.join(FILES_DIR)).map_err(io_error)? {
            let entry = entry.map_err(io_error)?;
            if let Ok(meta) = entry.metadata() {
                total = total.saturating_add(meta.len());
            }
        }
        Ok(total)
    }

    fn describe(&self, state: &State) -> CustomizationState {
        let stored = &state.stored;
        let slots = stored
            .shown
            .iter()
            .map(|shown| {
                let slot = &shown.slot;
                CachedSlot {
                    slot: slot.slot.clone(),
                    kind: slot.kind.to_string(),
                    revision: shown.revision.0,
                    item_id: slot.item.id.to_string(),
                    item_version: slot.item.version.clone(),
                    item_name: slot.item.name.clone(),
                    payload_json: slot.payload.to_string(),
                    files: slot
                        .files
                        .iter()
                        .map(|file| CachedFile {
                            path: file.path.clone(),
                            sha256: file.sha256.to_string(),
                            size: file.size,
                            media_type: file.media_type.clone(),
                            local_path: self.file_path(&file.sha256).to_string_lossy().into(),
                        })
                        .collect(),
                }
            })
            .collect();
        let mut missing: Vec<WantedFile> = Vec::new();
        let mut seen = BTreeSet::new();
        for slot in stored.latest.iter().flat_map(|latest| latest.slots.iter()) {
            for file in &slot.files {
                let here = fs::metadata(self.file_path(&file.sha256))
                    .is_ok_and(|meta| meta.len() == file.size);
                if !here && seen.insert(file.sha256.clone()) {
                    missing.push(WantedFile {
                        sha256: file.sha256.to_string(),
                        size: file.size,
                        media_type: file.media_type.clone(),
                    });
                }
            }
        }
        CustomizationState {
            revision: stored.latest.as_ref().map(|latest| latest.revision.0),
            slots,
            missing,
        }
    }
}

/// Whether the device keeps `slot`: a kind it renders, files within limits.
fn keeps(slot: &Slot, capabilities: &Capabilities) -> bool {
    capabilities.supports(&slot.kind) && slot.check_limits().is_ok()
}

/// `response` with only the slots the device keeps.
fn renderable(
    mut response: CustomizationResponse,
    capabilities: &Capabilities,
) -> CustomizationResponse {
    response.slots.retain(|slot| keeps(slot, capabilities));
    response
}

/// The first declaration of the file with this hash.
fn declared<'a>(
    mut slots: impl Iterator<Item = &'a Slot>,
    hash: &FileHash,
) -> Option<&'a SlotFile> {
    slots.find_map(|slot| slot.files.iter().find(|file| &file.sha256 == hash))
}

/// Makes a rename in `dir` last. Best effort: not every platform can.
fn sync_dir(dir: &Path) {
    #[cfg(unix)]
    if let Ok(dir) = File::open(dir) {
        let _ = dir.sync_all();
    }
    #[cfg(not(unix))]
    let _ = dir;
}

fn io_error(e: io::Error) -> SpiralError {
    SpiralError::Storage {
        message: e.to_string(),
    }
}
