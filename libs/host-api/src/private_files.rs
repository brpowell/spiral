//! Files only the user running the host may control: the identity key and
//! the paired-device database.
//!
//! On Unix a private file must sit in a folder owned by the current user
//! that no one else can write, be a regular file (not a symlink), be owned
//! by the current user and have mode 0600. Anything else is refused and
//! left as it is. On Windows these rely on the folder's ACL: keep them in a
//! per-user folder such as the app's local app data.

use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};

/// Why a private file or its folder was refused or couldn't be opened.
#[derive(Debug)]
pub(crate) enum FileError {
    Io {
        path: PathBuf,
        source: io::Error,
    },
    /// Someone else could change it. `reason` says how to fix it.
    Insecure {
        path: PathBuf,
        reason: String,
    },
}

/// Creates `dir` and any missing parents; on Unix, the ones it creates are
/// 0700. An existing folder is left as it is.
pub(crate) fn create_private_dir(dir: &Path) -> Result<(), FileError> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(dir).map_err(|source| FileError::Io {
        path: dir.to_path_buf(),
        source,
    })
}

/// Flushes `dir`'s entries, so a file just linked into it survives a crash.
/// Best effort.
pub(crate) fn sync_dir(dir: &Path) {
    #[cfg(unix)]
    if let Err(e) = File::open(dir).and_then(|d| d.sync_all()) {
        tracing::debug!(dir = %dir.display(), error = %e, "couldn't sync a private folder");
    }
    #[cfg(not(unix))]
    let _ = dir;
}

/// On Unix, refuses a folder that another user owns or can write, since
/// they could swap the files in it.
pub(crate) fn check_folder(dir: &Path) -> Result<(), FileError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let meta = std::fs::metadata(dir).map_err(|source| FileError::Io {
            path: dir.to_path_buf(),
            source,
        })?;
        if !meta.is_dir() {
            return Err(insecure(dir, "it is not a folder"));
        }
        if meta.uid() != current_uid() {
            return Err(insecure(
                dir,
                "the folder is owned by another user; use a folder of your own",
            ));
        }
        if meta.mode() & 0o022 != 0 {
            return Err(insecure(
                dir,
                &format!(
                    "other users can write to the folder (mode {:o}); run `chmod 700` on it",
                    meta.mode() & 0o777
                ),
            ));
        }
    }
    #[cfg(not(unix))]
    let _ = dir;
    Ok(())
}

/// Opens `path` for reading, or `None` if there is no file. On Unix it must
/// be a regular file, not a symlink, owned by the current user, mode 0600.
pub(crate) fn open_private_file(path: &Path) -> Result<Option<File>, FileError> {
    let io_err = |source| FileError::Io {
        path: path.to_path_buf(),
        source,
    };
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(&mut options, libc::O_NOFOLLOW);
    let file = match options.open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        #[cfg(unix)]
        Err(e) if e.raw_os_error() == Some(libc::ELOOP) => {
            return Err(insecure(
                path,
                "it is a symbolic link; replace it with the file itself",
            ))
        }
        Err(e) => return Err(io_err(e)),
    };
    let meta = file.metadata().map_err(io_err)?;
    if !meta.is_file() {
        return Err(insecure(path, "it is not a regular file"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.uid() != current_uid() {
            return Err(insecure(
                path,
                "it is owned by another user; only the user running the host may own it",
            ));
        }
        if meta.mode() & 0o077 != 0 {
            return Err(insecure(
                path,
                &format!(
                    "other users can read or write it (mode {:o}); run `chmod 600` on it",
                    meta.mode() & 0o777
                ),
            ));
        }
    }
    Ok(Some(file))
}

/// Creates an empty `path` that only the current user can read or write
/// (0600 on Unix), unless something is already there. Never follows a
/// symlink.
pub(crate) fn create_private_file(path: &Path) -> Result<(), FileError> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    match options.open(path) {
        Ok(_) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        Err(source) => Err(FileError::Io {
            path: path.to_path_buf(),
            source,
        }),
    }
}

fn insecure(path: &Path, reason: &str) -> FileError {
    FileError::Insecure {
        path: path.to_path_buf(),
        reason: reason.to_string(),
    }
}

#[cfg(unix)]
fn current_uid() -> u32 {
    // SAFETY: geteuid has no preconditions and can't fail.
    unsafe { libc::geteuid() }
}
