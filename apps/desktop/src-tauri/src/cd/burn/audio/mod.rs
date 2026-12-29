//! Library files to CD-ready audio: one PCM file and the disc layout that goes with it.
//!
//! Every source is decoded with the playback decoder (so MP3, Vorbis, Opus and AAC
//! encoder delay and padding are already trimmed), then converted to 44.1 kHz, 16-bit
//! stereo: mono is copied to both channels, other rates are resampled, and anything
//! that is not already 16-bit PCM is TPDF-dithered. 16-bit sources at 44.1 kHz come
//! through bit for bit.
//!
//! Tracks are grouped; a group plays without gaps. See [`layout`] for how the groups
//! and the silence between them are laid out on the disc.

pub mod layout;
mod quantize;
mod stream;

use std::cell::Cell;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};

use layout::{
    check_group_sizes, plan_layout, DiscLayout, LayoutError, PlannedTrack, GROUP_GAP_FRAMES,
};
use stream::{CdPcmWriter, PcmSource, WholeFile, WRITE_FAILED};

/// One track to burn.
#[derive(Debug, Clone, PartialEq)]
pub struct BurnTrack {
    pub path: PathBuf,
    pub isrc: Option<String>,
    /// How long the library says it is.
    pub recorded_seconds: Option<f64>,
}

/// Tracks that play back to back with no gap between them, in order.
#[derive(Debug, Clone, PartialEq)]
pub struct BurnGroup {
    pub tracks: Vec<BurnTrack>,
}

/// CD audio ready for the writer. The PCM file is deleted when this is dropped.
#[derive(Debug)]
pub struct PreparedDisc {
    pub layout: DiscLayout,
    /// Raw 44.1 kHz 16-bit little-endian stereo, `layout.total_bytes()` long, starting
    /// with track 1's pregap.
    pub pcm_path: PathBuf,
}

impl Drop for PreparedDisc {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.pcm_path);
    }
}

/// Why the audio couldn't be prepared.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PrepareError {
    /// This track (from 1) couldn't be read or decoded.
    Track { number: usize, message: String },
    /// The tracks don't make a disc.
    Layout(LayoutError),
    /// The audio file couldn't be written, most likely because the computer's disk is full.
    Storage(String),
    /// The watcher asked to stop.
    Cancelled,
}

impl std::fmt::Display for PrepareError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Track { message, .. } | Self::Storage(message) => f.write_str(message),
            Self::Layout(err) => err.fmt(f),
            Self::Cancelled => f.write_str("Cancelled"),
        }
    }
}

impl std::error::Error for PrepareError {}

/// Is told how many bytes of the PCM file are written, and returns `false` to stop.
pub type Watch<'a> = dyn FnMut(u64) -> bool + 'a;

const TEMP_FILE_PREFIX: &str = "spiral-cd-burn-";

/// Decodes and lays out `groups` into a new file in the temp folder.
pub fn prepare_disc_audio(
    groups: &[BurnGroup],
    watch: &mut Watch<'_>,
) -> Result<PreparedDisc, PrepareError> {
    let folder = std::env::temp_dir();
    remove_leftovers(&folder);
    let name = format!("{TEMP_FILE_PREFIX}{}.pcm", uuid::Uuid::now_v7());
    prepare_disc_audio_at(groups, &folder.join(name), watch)
}

/// Deletes audio that a crash or a force quit left behind. A file this old belongs to no burn.
fn remove_leftovers(folder: &Path) {
    const OLD: std::time::Duration = std::time::Duration::from_secs(24 * 60 * 60);
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let ours = entry
            .file_name()
            .to_str()
            .is_some_and(|name| name.starts_with(TEMP_FILE_PREFIX) && name.ends_with(".pcm"));
        let old = || {
            let modified = entry.metadata().ok()?.modified().ok()?;
            Some(modified.elapsed().ok()? > OLD)
        };
        if ours && old() == Some(true) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// Decodes and lays out `groups` into `pcm_path`, which is removed again on failure.
pub fn prepare_disc_audio_at(
    groups: &[BurnGroup],
    pcm_path: &Path,
    watch: &mut Watch<'_>,
) -> Result<PreparedDisc, PrepareError> {
    let storage = |err: std::io::Error| {
        PrepareError::Storage(format!("Couldn't write {}: {err}", pcm_path.display()))
    };
    let file = File::create(pcm_path).map_err(storage)?;
    let mut open = |track: &BurnTrack| -> Result<Box<dyn PcmSource>, String> {
        Ok(Box::new(WholeFile::open(track)?))
    };
    let stopped = Cell::new(false);
    let out = Watched {
        out: file,
        written: 0,
        watch,
        stopped: &stopped,
    };
    let written = write_disc(groups, &mut open, BufWriter::with_capacity(1 << 20, out)).and_then(
        |(layout, out)| {
            let out = out.into_inner().map_err(|err| storage(err.into_error()))?;
            out.out.sync_all().map_err(storage)?;
            Ok(layout)
        },
    );
    match written {
        Ok(layout) => Ok(PreparedDisc {
            layout,
            pcm_path: pcm_path.to_path_buf(),
        }),
        Err(err) => {
            let _ = std::fs::remove_file(pcm_path);
            Err(if stopped.get() {
                PrepareError::Cancelled
            } else {
                err
            })
        }
    }
}

/// Reports every write to the watcher, and fails once it wants to stop.
struct Watched<'a, 'b> {
    out: File,
    written: u64,
    watch: &'a mut Watch<'b>,
    stopped: &'a Cell<bool>,
}

impl Write for Watched<'_, '_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if !(self.watch)(self.written) {
            self.stopped.set(true);
            return Err(std::io::Error::other("stopped"));
        }
        let count = self.out.write(buf)?;
        self.written += count as u64;
        Ok(count)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.out.flush()
    }
}

/// Opens a track's decoded audio.
type OpenSource<'a> = dyn FnMut(&BurnTrack) -> Result<Box<dyn PcmSource>, String> + 'a;

/// Writes the whole disc to `out` and plans its layout.
fn write_disc<W: Write>(
    groups: &[BurnGroup],
    open: &mut OpenSource<'_>,
    out: W,
) -> Result<(DiscLayout, W), PrepareError> {
    let sizes: Vec<usize> = groups.iter().map(|group| group.tracks.len()).collect();
    check_group_sizes(&sizes).map_err(PrepareError::Layout)?;

    let mut writer = CdPcmWriter::new(out);
    let mut planned = Vec::with_capacity(groups.len());
    let mut number = 0;
    for group in groups {
        writer
            .write_silence(GROUP_GAP_FRAMES)
            .map_err(PrepareError::Storage)?;
        let written = writer.write_group(group.tracks.len(), &mut |index| {
            let track = &group.tracks[index];
            number += 1;
            open(track).map_err(|err| format!("{}: {err}", track.path.display()))
        });
        let lengths = written.map_err(|message| {
            if message.starts_with(WRITE_FAILED) {
                PrepareError::Storage(message)
            } else {
                PrepareError::Track { number, message }
            }
        })?;
        planned.push(
            group
                .tracks
                .iter()
                .zip(lengths)
                .map(|(track, frames)| PlannedTrack {
                    frames,
                    isrc: track.isrc.clone(),
                })
                .collect::<Vec<_>>(),
        );
    }

    let layout = plan_layout(&planned).map_err(PrepareError::Layout)?;
    let padding = layout.total_frames() - writer.frames();
    writer
        .write_silence(padding)
        .map_err(PrepareError::Storage)?;
    let mut out = writer.into_inner();
    out.flush()
        .map_err(|err| PrepareError::Storage(format!("{WRITE_FAILED}: {err}")))?;
    Ok((layout, out))
}

#[cfg(test)]
mod damage_tests;
#[cfg(test)]
pub(super) use damage_tests::noise_flac;
#[cfg(test)]
mod tests;
