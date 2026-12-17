//! What the host shows on its devices, as the API reads it.
//!
//! Only the host app touches `.spk` packs. It resolves what each device should
//! show into [`CustomizationResponse`] slots and implements
//! [`CustomizationSource`]; the API serves the slots, the files they name, and
//! the live notice when they change. The wire types are in
//! [`spiral_sync::customization`].

use crate::library::HostFuture;
use spiral_sync::{
    Capabilities, CustomizationResponse, CustomizationRevision, CustomizationStatus, FileHash,
    SlotKind,
};
use std::io::Read;
use std::path::PathBuf;
use tokio::sync::watch;

/// How many slots a device's status report may hold.
pub(crate) const MAX_STATUS_SLOTS: usize = 16;

/// How long a slot's `detail` in a status report may be, in characters.
/// Longer ones are cut.
pub(crate) const MAX_STATUS_DETAIL_CHARS: usize = 200;

/// What a host shows its devices, as the API reads it. Desktop implements it
/// over its installed packs; host-api never sees one.
///
/// The router holds it as `Arc<dyn CustomizationSource>`, like
/// [`HostLibrary`](crate::HostLibrary).
pub trait CustomizationSource: Send + Sync + 'static {
    /// What a device that renders `capabilities` should show now. A slot
    /// whose item the device can't render should hold a built-in item it
    /// can, or be left out; the API drops slots the device can't render or
    /// whose files break their kind's limits regardless.
    fn customization<'a>(
        &'a self,
        capabilities: &'a Capabilities,
    ) -> HostFuture<'a, CustomizationResponse>;

    /// The current revision, which moves on whenever any slot changes. The
    /// live channel tells subscribed devices of each new one.
    fn revisions(&self) -> watch::Receiver<CustomizationRevision>;

    /// The file with this hash, if a current slot names it. `None` for any
    /// other hash, so devices can fetch only what they are shown.
    fn file<'a>(&'a self, sha256: &'a FileHash) -> HostFuture<'a, Option<CustomizationFile>>;
}

/// A file a slot names, where the host keeps it. Build one with
/// [`CustomizationFile::new`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct CustomizationFile {
    /// Absolute path of the file, inside the host's installed item.
    pub path: PathBuf,
    /// The kind of the slot that names it, for its limits.
    pub kind: SlotKind,
    /// Its media type, as the slot gives it.
    pub media_type: String,
}

impl CustomizationFile {
    pub fn new(path: PathBuf, kind: SlotKind, media_type: impl Into<String>) -> Self {
        CustomizationFile {
            path,
            kind,
            media_type: media_type.into(),
        }
    }
}

/// Why a file can't be served.
#[derive(Debug)]
pub(crate) enum FileError {
    /// It's outside its kind's limits, or no longer has the hash it's served
    /// by. The host's fault: the device gets a 404 and keeps its fallback.
    Refused(String),
    Io(std::io::Error),
}

/// Reads a file named by `sha256`, within `file.kind`'s limits, and checks it
/// still has that hash.
pub(crate) fn read_file(file: &CustomizationFile, sha256: &FileHash) -> Result<Vec<u8>, FileError> {
    let limits = file
        .kind
        .limits()
        .ok_or_else(|| FileError::Refused(format!("unknown kind {}", file.kind)))?;
    if !limits.media_types.contains(&file.media_type.as_str()) {
        return Err(FileError::Refused(format!(
            "{} files are not allowed for {}",
            file.media_type, file.kind
        )));
    }
    let opened = std::fs::File::open(&file.path).map_err(FileError::Io)?;
    let mut bytes = Vec::new();
    // One byte past the limit tells a file that is too large.
    opened
        .take(limits.max_file_bytes + 1)
        .read_to_end(&mut bytes)
        .map_err(FileError::Io)?;
    if bytes.len() as u64 > limits.max_file_bytes {
        return Err(FileError::Refused(format!(
            "file over the {} limit",
            file.kind
        )));
    }
    if !sha256.matches(&bytes) {
        return Err(FileError::Refused(
            "file changed since it was hashed".into(),
        ));
    }
    Ok(bytes)
}

/// What the API serves a device: `response` without the slots it can't
/// render or whose files break their kind's limits.
pub(crate) fn servable(
    mut response: CustomizationResponse,
    capabilities: &Capabilities,
) -> CustomizationResponse {
    response.slots.retain(|slot| {
        if !capabilities.supports(&slot.kind) {
            return false;
        }
        match slot.check_limits() {
            Ok(()) => true,
            Err(e) => {
                tracing::warn!(slot = %slot.slot, kind = %slot.kind, error = %e, "dropped a slot");
                false
            }
        }
    });
    response
}

/// A status report as the host keeps it: no more than [`MAX_STATUS_SLOTS`]
/// slots, and details cut to [`MAX_STATUS_DETAIL_CHARS`]. `None` when it has
/// too many slots.
pub(crate) fn clean_status(mut status: CustomizationStatus) -> Option<CustomizationStatus> {
    if status.slots.len() > MAX_STATUS_SLOTS {
        return None;
    }
    for slot in &mut status.slots {
        if let Some(detail) = &mut slot.detail {
            let cleaned: String = detail
                .chars()
                .filter(|c| !c.is_control())
                .take(MAX_STATUS_DETAIL_CHARS)
                .collect();
            *detail = cleaned;
        }
    }
    Some(status)
}

/// The ETag of a response: its JSON's hash, so it changes with the device's
/// capabilities as well as the revision.
pub(crate) fn etag(response: &CustomizationResponse) -> String {
    let json = serde_json::to_vec(response).expect("a customization serializes");
    let digest = ring::digest::digest(&ring::digest::SHA256, &json);
    let hex: String = digest.as_ref()[..16]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    format!("\"{hex}\"")
}
