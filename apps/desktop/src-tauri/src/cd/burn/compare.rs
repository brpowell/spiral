//! Compares audio read back from a disc with the file it was burned from.
//!
//! Drives read audio a fixed number of frames early or late, a different number for each model.
//! So the two are lined up first, on a moment of the music that sounds like no other nearby.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::ops::Range;
use std::path::Path;

pub const CHANNELS: usize = 2;
/// More than any drive's read offset.
const MAX_OFFSET: usize = 5_000;
/// Length of the moment used to line the audio up: one sector.
const PROBE: usize = 588;
/// Moments tried in each track before giving up on it.
const PROBES_PER_TRACK: usize = 24;
const CHUNK: usize = 1 << 16;

/// The prepared PCM file: 16-bit little-endian stereo.
pub struct SentAudio {
    file: File,
    frames: u64,
}

impl SentAudio {
    pub fn open(path: &Path) -> io::Result<Self> {
        let file = File::open(path)?;
        let frames = file.metadata()?.len() / 4;
        Ok(Self { file, frames })
    }

    pub fn frames(&self) -> u64 {
        self.frames
    }

    /// Samples from `start` on, which must all be in the file.
    fn read(&mut self, start: u64, frames: usize) -> io::Result<Vec<i16>> {
        let mut bytes = vec![0; frames * 4];
        self.file.seek(SeekFrom::Start(start * 4))?;
        self.file.read_exact(&mut bytes)?;
        Ok(bytes
            .chunks_exact(2)
            .map(|pair| i16::from_le_bytes([pair[0], pair[1]]))
            .collect())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrackMatch {
    /// Lined up, and compared.
    Compared,
    /// It has moments to go by, but the disc doesn't have them where they belong.
    NotFound,
    /// Silent or repetitive throughout, so there is nothing to line up on.
    Featureless,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Comparison {
    /// Frames the drive reads too late (positive) or too early. Known once a track lined up.
    pub offset: Option<i64>,
    pub compared: u64,
    pub different: u64,
}

impl Comparison {
    /// Compares one track, whose first frame was sent as frame `start` of `sent`. What the drive
    /// reads from outside `within` is ignored: it isn't ours.
    ///
    /// A featureless track is only compared once another track has shown the drive's offset.
    pub fn add_track(
        &mut self,
        sent: &mut SentAudio,
        start: u64,
        within: &Range<u64>,
        read: &[i16],
    ) -> io::Result<TrackMatch> {
        let offset = match self.offset {
            Some(offset) => offset,
            None => match find_offset(sent, start, read)? {
                Ok(offset) => *self.offset.insert(offset),
                Err(reason) => return Ok(reason),
            },
        };
        self.compare(sent, start as i64 - offset, within, read)?;
        Ok(TrackMatch::Compared)
    }

    fn compare(
        &mut self,
        sent: &mut SentAudio,
        first: i64,
        within: &Range<u64>,
        read: &[i16],
    ) -> io::Result<()> {
        // Frame `i` of the track holds frame `first + i` of the file.
        let in_track = |frame: u64| {
            let last = (read.len() / CHANNELS) as i64;
            (frame.min(sent.frames) as i64 - first).clamp(0, last) as usize
        };
        let (mut at, end) = (in_track(within.start), in_track(within.end));
        while at < end {
            let count = CHUNK.min(end - at);
            let expected = sent.read((first + at as i64) as u64, count)?;
            let got = &read[at * CHANNELS..(at + count) * CHANNELS];
            self.compared += count as u64;
            if expected != got {
                self.different += expected
                    .chunks_exact(CHANNELS)
                    .zip(got.chunks_exact(CHANNELS))
                    .filter(|(a, b)| a != b)
                    .count() as u64;
            }
            at += count;
        }
        Ok(())
    }
}

/// Where the drive puts this track's audio, or why that can't be told.
fn find_offset(
    sent: &mut SentAudio,
    start: u64,
    read: &[i16],
) -> io::Result<Result<i64, TrackMatch>> {
    let frames = (read.len() / CHANNELS).min((sent.frames.saturating_sub(start)) as usize);
    let area = 2 * MAX_OFFSET + PROBE;
    let Some(room) = frames.checked_sub(area) else {
        return Ok(Err(TrackMatch::Featureless));
    };
    let mut reason = TrackMatch::Featureless;
    for step in 0..PROBES_PER_TRACK {
        let at = room * step / PROBES_PER_TRACK;
        let nearby = sent.read(start + at as u64, area)?;
        let probe = &nearby[MAX_OFFSET * CHANNELS..(MAX_OFFSET + PROBE) * CHANNELS];
        if occurrences(probe, &nearby) != [MAX_OFFSET] {
            continue;
        }
        let found = occurrences(probe, &read[at * CHANNELS..(at + area) * CHANNELS]);
        if let [position] = found[..] {
            return Ok(Ok(position as i64 - MAX_OFFSET as i64));
        }
        reason = TrackMatch::NotFound;
    }
    Ok(Err(reason))
}

/// Frames at which `probe` starts in `audio`; two are enough to know it isn't unique.
fn occurrences(probe: &[i16], audio: &[i16]) -> Vec<usize> {
    audio
        .windows(probe.len())
        .step_by(CHANNELS)
        .enumerate()
        .filter(|(_, window)| *window == probe)
        .map(|(frame, _)| frame)
        .take(2)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAMES: usize = 60_000;
    const ALL: Range<u64> = 0..u64::MAX;

    /// Noise: every moment is different.
    fn noise(frames: usize) -> Vec<i16> {
        (0..(frames * CHANNELS) as u32)
            .map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as i16)
            .collect()
    }

    fn sent(samples: &[i16]) -> SentAudio {
        let mut file = tempfile::tempfile().unwrap();
        let bytes: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
        io::Write::write_all(&mut file, &bytes).unwrap();
        SentAudio {
            file,
            frames: (samples.len() / CHANNELS) as u64,
        }
    }

    /// What a drive with this offset returns for the whole disc.
    fn read_at(samples: &[i16], offset: isize) -> Vec<i16> {
        let skip = offset.unsigned_abs() * CHANNELS;
        if offset >= 0 {
            [&vec![0; skip], &samples[..samples.len() - skip]].concat()
        } else {
            [&samples[skip..], &vec![0; skip]].concat()
        }
    }

    #[test]
    fn audio_is_compared_at_the_drives_offset() {
        let audio = noise(FRAMES);
        for offset in [0isize, 6, 667, -582] {
            let read = read_at(&audio, offset);
            let mut comparison = Comparison::default();
            // Two tracks, the second with the first one's offset.
            let (first, second) = read.split_at(35_000 * CHANNELS);
            let mut sent = sent(&audio);
            for (start, track) in [(0, first), (35_000, second)] {
                let result = comparison.add_track(&mut sent, start, &ALL, track).unwrap();
                assert_eq!(result, TrackMatch::Compared);
            }
            let compared = (FRAMES - offset.unsigned_abs()) as u64;
            assert_eq!(
                comparison,
                Comparison {
                    offset: Some(offset as i64),
                    compared,
                    different: 0
                }
            );
        }
    }

    #[test]
    fn whats_outside_the_track_is_ignored() {
        let audio = noise(FRAMES);
        let mut read = read_at(&audio, -100);
        // The drive's own silence, where the file goes on.
        read[29_900 * CHANNELS..].fill(0);
        read.truncate(30_000 * CHANNELS);
        let mut comparison = Comparison::default();
        comparison
            .add_track(&mut sent(&audio), 0, &(0..30_000), &read)
            .unwrap();
        assert_eq!((comparison.compared, comparison.different), (29_900, 0));
    }

    #[test]
    fn a_wrong_sample_is_found() {
        let audio = noise(FRAMES);
        let mut read = audio.clone();
        read[70_001] ^= 1;
        let mut comparison = Comparison::default();
        comparison
            .add_track(&mut sent(&audio), 0, &ALL, &read)
            .unwrap();
        assert_eq!(comparison.different, 1);
    }

    #[test]
    fn a_damaged_or_silent_moment_doesnt_stop_the_comparison() {
        let mut audio = noise(FRAMES);
        audio[..30_000].fill(0);
        let mut read = audio.clone();
        read[30_000..50_000].fill(7);
        let mut comparison = Comparison::default();
        let result = comparison
            .add_track(&mut sent(&audio), 0, &ALL, &read)
            .unwrap();
        assert_eq!(result, TrackMatch::Compared);
        assert_eq!(comparison.offset, Some(0));
        assert!(comparison.different > 9_900);
    }

    #[test]
    fn other_audio_is_not_found() {
        let audio = noise(FRAMES);
        let mut comparison = Comparison::default();
        let result = comparison.add_track(&mut sent(&audio), 0, &ALL, &vec![0; audio.len()]);
        assert_eq!(result.unwrap(), TrackMatch::NotFound);
        assert_eq!(comparison, Comparison::default());
    }

    #[test]
    fn silence_and_loops_have_nothing_to_line_up_on() {
        let beat = noise(500).repeat(FRAMES / 500);
        for audio in [vec![0; FRAMES * CHANNELS], beat] {
            let mut comparison = Comparison::default();
            let result = comparison.add_track(&mut sent(&audio), 0, &ALL, &audio);
            assert_eq!(result.unwrap(), TrackMatch::Featureless);
        }
    }

    #[test]
    fn a_silent_track_is_compared_once_the_offset_is_known() {
        let silence = vec![0; FRAMES * CHANNELS];
        let mut comparison = Comparison {
            offset: Some(6),
            ..Default::default()
        };
        let result = comparison.add_track(&mut sent(&silence), 0, &ALL, &silence);
        assert_eq!(result.unwrap(), TrackMatch::Compared);
        assert_eq!(comparison.different, 0);
    }
}
