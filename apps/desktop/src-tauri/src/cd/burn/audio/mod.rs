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

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};

use crate::file_playback::decoder::StreamingDecoder;

use layout::{check_group_sizes, plan_layout, DiscLayout, PlannedTrack, GROUP_GAP_FRAMES};
use stream::{CdPcmWriter, PcmSource};

/// One track to burn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BurnTrack {
    pub path: PathBuf,
    pub isrc: Option<String>,
}

/// Tracks that play back to back with no gap between them, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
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

/// Decodes and lays out `groups` into a new file in the temp folder.
pub fn prepare_disc_audio(groups: &[BurnGroup]) -> Result<PreparedDisc, String> {
    let name = format!("spiral-cd-burn-{}.pcm", uuid::Uuid::now_v7());
    prepare_disc_audio_at(groups, &std::env::temp_dir().join(name))
}

/// Decodes and lays out `groups` into `pcm_path`, which is removed again on failure.
pub fn prepare_disc_audio_at(
    groups: &[BurnGroup],
    pcm_path: &Path,
) -> Result<PreparedDisc, String> {
    let file = File::create(pcm_path)
        .map_err(|err| format!("Couldn't create {}: {err}", pcm_path.display()))?;
    let mut open = |track: &BurnTrack| -> Result<Box<dyn PcmSource>, String> {
        Ok(Box::new(StreamingDecoder::open(&track.path)?))
    };
    let written = write_disc(groups, &mut open, BufWriter::new(file)).and_then(|(layout, out)| {
        out.into_inner()
            .map_err(|err| format!("Couldn't write {}: {}", pcm_path.display(), err.error()))?
            .sync_all()
            .map_err(|err| format!("Couldn't write {}: {err}", pcm_path.display()))?;
        Ok(layout)
    });
    match written {
        Ok(layout) => Ok(PreparedDisc {
            layout,
            pcm_path: pcm_path.to_path_buf(),
        }),
        Err(err) => {
            let _ = std::fs::remove_file(pcm_path);
            Err(err)
        }
    }
}

/// Opens a track's decoded audio.
type OpenSource<'a> = dyn FnMut(&BurnTrack) -> Result<Box<dyn PcmSource>, String> + 'a;

/// Writes the whole disc to `out` and plans its layout.
fn write_disc<W: Write>(
    groups: &[BurnGroup],
    open: &mut OpenSource<'_>,
    out: W,
) -> Result<(DiscLayout, W), String> {
    let sizes: Vec<usize> = groups.iter().map(|group| group.tracks.len()).collect();
    check_group_sizes(&sizes).map_err(|err| err.to_string())?;

    let mut writer = CdPcmWriter::new(out);
    let mut planned = Vec::with_capacity(groups.len());
    for group in groups {
        writer.write_silence(GROUP_GAP_FRAMES)?;
        let lengths = writer.write_group(group.tracks.len(), &mut |index| {
            let track = &group.tracks[index];
            open(track).map_err(|err| format!("{}: {err}", track.path.display()))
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

    let layout = plan_layout(&planned).map_err(|err| err.to_string())?;
    let padding = layout.total_frames() - writer.frames();
    writer.write_silence(padding)?;
    let mut out = writer.into_inner();
    out.flush()
        .map_err(|err| format!("Couldn't write the CD audio file: {err}"))?;
    Ok((layout, out))
}

#[cfg(test)]
mod tests;
