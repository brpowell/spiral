//! What an item folder may hold, on disk: folders and regular files with one
//! name each. Installing an item and serving its files to devices both hold
//! files to these rules, so a link can't slip in through either.

use std::fs::{File, Metadata};
use std::io;
use std::path::Path;

#[cfg(windows)]
pub(crate) use windows_file::identity;

/// Whether `meta` is a link of any kind: a symlink, or on Windows any
/// reparse point (junctions and mount points among them, but also cloud
/// placeholders and the like, which an item has no need for).
pub(crate) fn is_link(meta: &Metadata) -> bool {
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
    pub(crate) fn identity(file: &File) -> io::Result<(PathBuf, u32)> {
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
pub(crate) fn open_no_follow(path: &Path) -> io::Result<File> {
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

/// Whether the file at `path`, whose own metadata is `meta`, has other
/// names: hard links, any of which may be outside the item.
pub(crate) fn has_other_names(path: &Path, meta: &Metadata) -> io::Result<bool> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let _ = path;
        Ok(meta.nlink() > 1)
    }
    #[cfg(windows)]
    {
        let _ = meta;
        Ok(identity(&open_no_follow(path)?)?.1 > 1)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (path, meta);
        Ok(false)
    }
}
