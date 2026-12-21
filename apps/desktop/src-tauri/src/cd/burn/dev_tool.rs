//! What the `cd_burn` developer tool does: check a real drive, burn a test disc on it, and
//! compare the burned disc with what was sent.
//!
//! The audio is made up: a slow sweep that runs on without a break through all tracks of a
//! group, with a little noise so every moment of it is unique. Tracks change part-way through a
//! sector, as they do on real albums.

use std::fs;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::Instant;

use super::audio::{prepare_disc_audio_at, BurnGroup, BurnTrack, PreparedDisc};
use super::drive::{query_drive, ClaimedDrive};
use super::writer::events::BurnEvent;
use super::writer::mode::choose_mode;
use super::writer::{check_drive, BurnOptions, BurnPlan};
use crate::cd::cd_text_encode::{encode_cd_text, CdTextAlbum, CdTextTrack};
use crate::cd::platform;
use crate::cd::playback::damage::RipBudget;
use crate::cd::playback::read_track_pcm;

/// Frames in each track of each group. None is a whole number of sectors.
const GROUPS: [&[u64]; 2] = [&[882_123, 750_311, 700_001], &[620_011, 530_003]];
const CATALOG_NUMBER: &str = "4006381333931";
const CHANNELS: usize = 2;
/// The writer's file starts with the first pregap, which players and rippers skip.
const PREGAP_BYTES: usize = 150 * 2352;
/// More than any drive's read offset.
const MAX_OFFSET_FRAMES: usize = 5_000;

pub struct BurnRequest<'a> {
    pub drive_id: &'a str,
    /// Where the audio is prepared and kept, for [`verify`].
    pub work_dir: &'a Path,
    /// `false` burns with the laser off.
    pub real: bool,
    /// Units of 1000 bytes/s.
    pub speed: Option<u16>,
    /// Repeats the audio's length this many times, for a longer burn.
    pub stretch: u64,
}

/// Print what the drive and disc can do. Changes nothing.
pub fn check(drive_id: &str, claim: bool) -> Result<(), String> {
    let report = if claim {
        let mut drive = ClaimedDrive::claim(drive_id).map_err(|err| format!("{err:?}"))?;
        let report = check_drive(&mut drive);
        println!("released, drive is now {:?}", drive.release());
        report
    } else {
        query_drive(drive_id)
    }
    .map_err(|err| format!("{err:?}"))?;
    println!("{report:#?}");
    println!("mode: {:?}", choose_mode(&report, true));
    Ok(())
}

/// Burn the made-up disc and print everything the writer reports.
pub fn burn(request: &BurnRequest<'_>) -> Result<(), String> {
    let disc = prepare(request.work_dir, request.stretch)?;
    let text = encode_cd_text(&album())?;
    let plan = BurnPlan {
        layout: disc.layout.clone(),
        pcm_path: disc.pcm_path.clone(),
        cd_text_packs: text.packs,
        catalog_number: Some(CATALOG_NUMBER.to_string()),
    };
    println!("{:#?}", plan.layout);

    let options = BurnOptions {
        speed: request.speed,
        test_burn: !request.real,
        trace: true,
    };
    let start = Instant::now();
    let mut print = |event: BurnEvent| {
        let line = serde_json::to_string(&event).unwrap_or_else(|_| format!("{event:?}"));
        println!("{:9.3} {line}", start.elapsed().as_secs_f64());
    };
    let mut drive = ClaimedDrive::claim(request.drive_id).map_err(|err| format!("{err:?}"))?;
    let result = super::writer::burn(
        &mut drive,
        &plan,
        &options,
        &AtomicBool::new(false),
        &mut print,
    );
    println!("released, drive is now {:?}", drive.release());
    println!("{:#?}", result.map_err(|err| format!("{err:?}"))?);
    Ok(())
}

/// Read the disc back with the app's own reading code and compare it with what was sent.
pub fn verify(drive_id: &str, work_dir: &Path) -> Result<(), String> {
    let disc = platform::get_disc_info(drive_id)?.ok_or("There is no disc in the drive")?;
    println!("{disc:#?}");
    let text = platform::get_disc_cdtext(drive_id)?;
    println!("{text:#?}");

    let sent = fs::read(sent_path(work_dir)).map_err(|err| err.to_string())?;
    let sent = samples(
        sent.get(PREGAP_BYTES..)
            .ok_or("The sent audio is too short")?,
    );
    let mut read = Vec::with_capacity(sent.len());
    for track in &disc.tracks {
        let pcm = read_track_pcm(drive_id, track.number, &RipBudget::new())?;
        println!(
            "track {}: {} frames",
            track.number,
            pcm.samples.len() / CHANNELS
        );
        read.extend(pcm.samples);
    }

    let expected = album();
    let titles: Vec<&str> = expected.tracks.iter().map(|t| t.title.as_str()).collect();
    let read_titles: Vec<&str> = text.as_ref().map_or_else(Vec::new, |text| {
        text.track_titles.iter().map(|t| t.title.as_str()).collect()
    });
    let text_matches = read_titles == titles
        && text.as_ref().and_then(|t| t.album.as_deref()) == Some(expected.title.as_str());
    let comparison = compare(&sent, &read);
    println!("frames sent {}, read {}", sent.len() / 2, read.len() / 2);
    println!("CD-Text matches: {text_matches}");
    println!("audio: {comparison:?}");
    match comparison {
        Some(Comparison { different: 0, .. }) if text_matches => Ok(()),
        _ => Err("The disc is not what was sent".to_string()),
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Comparison {
    /// Frames the drive reads too late (positive) or too early.
    offset: isize,
    compared: usize,
    different: usize,
}

/// Compare stereo samples at the drive's read offset. `None` if they don't line up anywhere.
fn compare(sent: &[i16], read: &[i16]) -> Option<Comparison> {
    const PROBE: usize = 588 * CHANNELS;
    // The middle, far from anything an offset can push off the disc.
    let probe_at = sent.len().min(read.len()) / 4 * CHANNELS;
    let probe = sent.get(probe_at..probe_at + PROBE)?;
    let limit = (MAX_OFFSET_FRAMES * CHANNELS) as isize;
    let offset = (-limit..=limit)
        .step_by(CHANNELS)
        .filter_map(|offset| Some((offset, probe_at.checked_add_signed(offset)?)))
        .find(|&(_, at)| read.get(at..at + PROBE) == Some(probe))?
        .0;
    let skip = offset.unsigned_abs();
    let (sent, read) = if offset >= 0 {
        (sent, read.get(skip..)?)
    } else {
        (sent.get(skip..)?, read)
    };
    let frames = || sent.chunks_exact(CHANNELS).zip(read.chunks_exact(CHANNELS));
    Some(Comparison {
        offset: offset / CHANNELS as isize,
        compared: frames().count(),
        different: frames().filter(|(a, b)| a != b).count(),
    })
}

fn samples(bytes: &[u8]) -> Vec<i16> {
    bytes
        .chunks_exact(2)
        .map(|pair| i16::from_le_bytes([pair[0], pair[1]]))
        .collect()
}

fn sent_path(work_dir: &Path) -> PathBuf {
    work_dir.join("sent.pcm")
}

fn album() -> CdTextAlbum {
    let track = |title: &str, isrc: &str| CdTextTrack {
        title: title.to_string(),
        performer: "Spiral Test Tones".to_string(),
        isrc: Some(isrc.to_string()),
        ..Default::default()
    };
    CdTextAlbum {
        title: "Spiral Burn Test".to_string(),
        performer: "Spiral Test Tones".to_string(),
        catalog_number: Some(CATALOG_NUMBER.to_string()),
        tracks: vec![
            track("Sweep One", "QZSPL2600001"),
            track("Sweep Two, No Gap", "QZSPL2600002"),
            track("Sweep Thr\u{e9}\u{e9}", "QZSPL2600003"),
            track("After the Gap", "QZSPL2600004"),
            track("The End", "QZSPL2600005"),
        ],
        ..Default::default()
    }
}

/// Write the tracks as WAV files, then run them through the real audio preparation.
fn prepare(work_dir: &Path, stretch: u64) -> Result<PreparedDisc, String> {
    fs::create_dir_all(work_dir).map_err(|err| err.to_string())?;
    let codes: Vec<Option<String>> = album().tracks.into_iter().map(|t| t.isrc).collect();
    let mut tone = Tone::default();
    let mut groups = Vec::new();
    let mut number = 0;
    for lengths in GROUPS {
        let mut tracks = Vec::new();
        for frames in lengths {
            let path = work_dir.join(format!("track-{}.wav", number + 1));
            write_wav(&path, frames * stretch.max(1), &mut tone)
                .map_err(|err| format!("{}: {err}", path.display()))?;
            tracks.push(BurnTrack {
                path,
                isrc: codes[number].clone(),
            });
            number += 1;
        }
        groups.push(BurnGroup { tracks });
    }
    let disc = prepare_disc_audio_at(&groups, &work_dir.join("burn.pcm"))?;
    fs::copy(&disc.pcm_path, sent_path(work_dir)).map_err(|err| err.to_string())?;
    Ok(disc)
}

/// The endless sweep: its phase carries over from one track to the next.
struct Tone {
    frame: u64,
    phase: [f64; CHANNELS],
    noise: u32,
}

impl Default for Tone {
    fn default() -> Self {
        Self {
            frame: 0,
            phase: [0.0; CHANNELS],
            noise: 0x5E1F_1E55,
        }
    }
}

impl Tone {
    fn next_frame(&mut self) -> [i16; CHANNELS] {
        let seconds = self.frame as f64 / 44_100.0;
        self.frame += 1;
        let sweep = (seconds / 20.0).sin();
        let hertz = [330.0 + 110.0 * sweep, 495.0 - 165.0 * sweep];
        let mut frame = [0; CHANNELS];
        for channel in 0..CHANNELS {
            self.phase[channel] = (self.phase[channel] + hertz[channel] / 44_100.0).fract();
            // Xorshift: a few bits of noise, the same on every run.
            self.noise ^= self.noise << 13;
            self.noise ^= self.noise >> 17;
            self.noise ^= self.noise << 5;
            let noise = (self.noise % 9) as i16 - 4;
            let tone = (self.phase[channel] * std::f64::consts::TAU).sin() * 8_000.0;
            frame[channel] = tone as i16 + noise;
        }
        frame
    }
}

fn write_wav(path: &Path, frames: u64, tone: &mut Tone) -> std::io::Result<()> {
    let data_bytes = u32::try_from(frames * 4).map_err(std::io::Error::other)?;
    let mut out = BufWriter::new(fs::File::create(path)?);
    out.write_all(b"RIFF")?;
    out.write_all(&(36 + data_bytes).to_le_bytes())?;
    out.write_all(b"WAVEfmt ")?;
    out.write_all(&16u32.to_le_bytes())?;
    out.write_all(&1u16.to_le_bytes())?; // PCM
    out.write_all(&2u16.to_le_bytes())?;
    out.write_all(&44_100u32.to_le_bytes())?;
    out.write_all(&176_400u32.to_le_bytes())?;
    out.write_all(&4u16.to_le_bytes())?;
    out.write_all(&16u16.to_le_bytes())?;
    out.write_all(b"data")?;
    out.write_all(&data_bytes.to_le_bytes())?;
    for _ in 0..frames {
        for sample in tone.next_frame() {
            out.write_all(&sample.to_le_bytes())?;
        }
    }
    out.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(frames: usize) -> Vec<i16> {
        let mut tone = Tone::default();
        (0..frames).flat_map(|_| tone.next_frame()).collect()
    }

    #[test]
    fn audio_is_compared_at_the_drives_offset() {
        let sent = tone(40_000);
        for offset in [0isize, 6, 667, -582] {
            let skip = offset.unsigned_abs() * CHANNELS;
            let read = if offset >= 0 {
                [vec![0; skip], sent[..sent.len() - skip].to_vec()].concat()
            } else {
                [sent[skip..].to_vec(), vec![0; skip]].concat()
            };
            let found = compare(&sent, &read).unwrap();
            assert_eq!(found.offset, offset);
            let compared = 40_000 - offset.unsigned_abs();
            assert_eq!(found.compared, compared);
            assert_eq!(found.different, 0);
        }
    }

    #[test]
    fn a_wrong_sample_is_found() {
        let sent = tone(40_000);
        let mut read = sent.clone();
        read[70_001] ^= 1;
        assert_eq!(compare(&sent, &read).unwrap().different, 1);
        assert_eq!(compare(&sent, &vec![0; sent.len()]), None);
    }
}
