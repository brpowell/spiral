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
use std::io::{Read, Seek};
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

/// Checks a file named by `sha256` before it is served: within
/// `file.kind`'s limits, and still with that hash. Reads it in chunks, so a
/// large file is never held in memory.
///
/// Returns the handle it hashed, rewound, with its length, so the route
/// sends the bytes it checked (see [`file_body`](crate::file_body)). The
/// open refuses a link only at the path's last part (a symlink, or a reparse
/// point on Windows); a link earlier in the path is followed. What makes the
/// file safe to send is the hash check: whatever was opened, its bytes are
/// the ones the slot named. Devices check the hash on arrival too.
pub(crate) fn check_file(
    file: &CustomizationFile,
    sha256: &FileHash,
) -> Result<(std::fs::File, u64), FileError> {
    let limits = file
        .kind
        .limits()
        .ok_or_else(|| FileError::Refused(format!("unknown kind {}", file.kind)))?;
    let Some(max_bytes) = limits.max_file_bytes(&file.media_type) else {
        return Err(FileError::Refused(format!(
            "{} files are not allowed for {}",
            file.media_type, file.kind
        )));
    };
    let too_large = || FileError::Refused(format!("file over the {} limit", file.kind));
    let mut opened = open_no_follow(&file.path).map_err(|e| {
        // O_NOFOLLOW's answer for a link: the host's fault, like a bad hash.
        #[cfg(unix)]
        if e.raw_os_error() == Some(libc::ELOOP) {
            return FileError::Refused("a symlink, not a file".into());
        }
        FileError::Io(e)
    })?;
    let meta = opened.metadata().map_err(FileError::Io)?;
    if !meta.is_file() {
        return Err(FileError::Refused("not a regular file".into()));
    }
    if meta.len() > max_bytes {
        return Err(too_large());
    }
    let mut digest = ring::digest::Context::new(&ring::digest::SHA256);
    let mut buffer = vec![0; 64 * 1024];
    let mut read: u64 = 0;
    loop {
        let n = match opened.read(&mut buffer) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(FileError::Io(e)),
        };
        read += n as u64;
        // It grew since its size was read.
        if read > max_bytes {
            return Err(too_large());
        }
        digest.update(&buffer[..n]);
    }
    let hex: String = digest
        .finish()
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    if hex != sha256.as_str() {
        return Err(FileError::Refused(
            "file changed since it was hashed".into(),
        ));
    }
    opened
        .seek(std::io::SeekFrom::Start(0))
        .map_err(FileError::Io)?;
    Ok((opened, read))
}

/// Opens `path` for reading without following a link at its last part (links
/// earlier in the path are followed), and
/// without blocking on a FIFO (the regular-file check then refuses it).
fn open_no_follow(path: &std::path::Path) -> std::io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_FLAG_OPEN_REPARSE_POINT: a link is opened as itself, which
        // isn't a regular file, rather than what it points to.
        options.custom_flags(0x0020_0000);
    }
    options.open(path)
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
