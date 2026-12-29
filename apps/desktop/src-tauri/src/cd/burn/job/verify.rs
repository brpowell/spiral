//! Whether the disc has on it what was sent: reads it back the way the CD view and imports do.

use std::ops::{Range, RangeInclusive};
use std::path::Path;

use serde::Serialize;

use crate::cd::burn::audio::layout::{DiscLayout, FRAMES_PER_SECTOR, SECTORS_PER_SECOND};
use crate::cd::burn::compare::{Comparison, SentAudio, TrackMatch, CHANNELS};
use crate::cd::burn::writer::mode::BurnMode;
use crate::cd::burn::writer::track_at_once_ranges;
use crate::cd::cd_text_encode::{CdTextAlbum, CdTextChange, CdTextChangeKind, CdTextField};
use crate::cd::types::{CdDisc, CdDiscCdText, CdDiscState};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Check {
    Passed,
    Failed,
    /// The disc, or part of it, couldn't be read back.
    Unreadable,
    /// Not asked for, not written, or stopped by the user.
    Skipped,
}

/// What came of reading the finished disc back.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Verification {
    pub track_list: Check,
    pub cd_text: Check,
    pub audio: Check,
}

impl Verification {
    pub fn passed(&self) -> bool {
        [self.track_list, self.cd_text, self.audio]
            .iter()
            .all(|check| matches!(check, Check::Passed | Check::Skipped))
    }
}

/// One track as it should be on the disc.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExpectedTrack {
    /// The lengths a system may state for it. The longest is from its start to the next track's, or
    /// to the end of the disc.
    sectors: RangeInclusive<u32>,
    /// Where its audio is in the prepared file, in frames.
    start_frame: u64,
    /// Frames that came from the file. Whatever follows on the disc is the drive's own silence.
    frames: u64,
    /// The part of the file that is on the disc without a break around this track.
    unbroken: Range<u64>,
}

/// Sectors by which macOS states a burned track too short. It also leaves out the pause before the
/// next track. The disc's own table of contents has both right.
const SHORT_LENGTH: u32 = 2;

/// The tracks a burn in this mode leaves on the disc.
pub fn expected_tracks(layout: &DiscLayout, mode: BurnMode) -> Vec<ExpectedTrack> {
    if mode == BurnMode::TrackAtOnce {
        // The drive adds about 2 s between tracks, and lists differ on whom they belong to.
        const DRIVES_OWN_GAP: u32 = 160;
        return track_at_once_ranges(layout)
            .into_iter()
            .map(|range| {
                let sectors = range.end - range.start;
                let frames = |sector: u32| u64::from(sector) * FRAMES_PER_SECTOR;
                ExpectedTrack {
                    sectors: sectors.saturating_sub(SHORT_LENGTH)..=sectors + DRIVES_OWN_GAP,
                    start_frame: frames(range.start),
                    frames: frames(sectors),
                    unbroken: frames(range.start)..frames(range.end),
                }
            })
            .collect();
    }
    let tracks = &layout.tracks;
    tracks
        .iter()
        .enumerate()
        .map(|(index, track)| {
            let end = tracks
                .get(index + 1)
                .map_or(layout.total_sectors, |next| next.start_sector);
            let sectors = end - track.start_sector;
            ExpectedTrack {
                sectors: track.length_sectors.saturating_sub(SHORT_LENGTH)..=sectors,
                start_frame: u64::from(track.start_sector) * FRAMES_PER_SECTOR,
                frames: u64::from(sectors) * FRAMES_PER_SECTOR,
                unbroken: 0..layout.total_frames(),
            }
        })
        .collect()
}

pub fn check_track_list(disc: &CdDisc, expected: &[ExpectedTrack]) -> Check {
    let matches = disc.state == CdDiscState::Audio
        && disc.tracks.len() == expected.len()
        && disc.tracks.iter().zip(expected).all(|(track, expected)| {
            track.duration_seconds.is_some_and(|seconds| {
                let sectors = (seconds * f64::from(SECTORS_PER_SECOND)).round() as u32;
                expected.sectors.contains(&sectors)
            })
        });
    if matches {
        Check::Passed
    } else {
        Check::Failed
    }
}

/// Compares the titles and the album artist with what the encoder said it would write.
pub fn check_cd_text(
    read: Option<&CdDiscCdText>,
    album: &CdTextAlbum,
    changes: &[CdTextChange],
) -> Check {
    let written = |track: u8, field: CdTextField, original: &str| -> String {
        let change = changes
            .iter()
            // The last one counts: a text can be transliterated and then cut short.
            .rfind(|change| change.track == track && change.field == field);
        normalize(match change.map(|change| &change.kind) {
            None => original,
            Some(
                CdTextChangeKind::Transliterated { written }
                | CdTextChangeKind::TruncatedForSpace { written },
            ) => written,
            Some(_) => "",
        })
    };
    let title = written(0, CdTextField::Title, &album.title);
    let performer = written(0, CdTextField::Performer, &album.performer);
    let titles: Vec<(u32, String)> = album
        .tracks
        .iter()
        .zip(1u8..)
        .map(|(track, number)| {
            let title = written(number, CdTextField::Title, &track.title);
            (u32::from(number), title)
        })
        .filter(|(_, title)| !title.is_empty())
        .collect();
    if title.is_empty() && performer.is_empty() && titles.is_empty() {
        return Check::Skipped;
    }
    let Some(read) = read else {
        return Check::Unreadable;
    };
    let same = |expected: &str, read: Option<&str>| {
        expected.is_empty() || read.is_some_and(|read| normalize(read) == expected)
    };
    let matches = same(&title, read.album.as_deref())
        && same(&performer, read.artist.as_deref())
        && titles.iter().all(|(number, title)| {
            let read = read.track_titles.iter().find(|t| t.number == *number);
            same(title, read.map(|track| track.title.as_str()))
        });
    if matches {
        Check::Passed
    } else {
        Check::Failed
    }
}

/// Readers trim and join lines in their own ways.
fn normalize(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Compares the audio of every track with the prepared file. `read_track` is given the track's
/// number; `keep_going` is asked before each track, with the share of the disc done so far. Told to
/// stop, this still reports a difference it has already found.
pub fn check_audio(
    pcm_path: &Path,
    expected: &[ExpectedTrack],
    read_track: &mut dyn FnMut(u32) -> Result<Vec<i16>, String>,
    keep_going: &mut dyn FnMut(f64) -> bool,
) -> Result<(Check, Comparison), String> {
    let mut sent = SentAudio::open(pcm_path).map_err(|err| err.to_string())?;
    let total = sent.frames() as f64;
    let mut comparison = Comparison::default();
    let mut done = 0;
    let mut featureless = Vec::new();
    // Stopping early doesn't undo what was found by then.
    let stopped = |comparison: &Comparison| match comparison.different {
        0 => Check::Skipped,
        _ => Check::Failed,
    };
    let mut add = |comparison: &mut Comparison, index: usize| -> Result<TrackMatch, String> {
        let track = &expected[index];
        let mut read = read_track(index as u32 + 1)?;
        read.truncate(track.frames as usize * CHANNELS);
        comparison
            .add_track(&mut sent, track.start_frame, &track.unbroken, &read)
            .map_err(|err| err.to_string())
    };
    for (index, track) in expected.iter().enumerate() {
        if !keep_going(done as f64 / total) {
            return Ok((stopped(&comparison), comparison));
        }
        match add(&mut comparison, index)? {
            TrackMatch::Compared => {}
            TrackMatch::NotFound => return Ok((Check::Failed, comparison)),
            TrackMatch::Featureless => featureless.push(index),
        }
        done += track.frames;
    }
    if !featureless.is_empty() {
        // On a disc without a single distinct moment, any offset is as good as another.
        comparison.offset.get_or_insert(0);
        for index in featureless {
            if !keep_going(1.0) {
                return Ok((stopped(&comparison), comparison));
            }
            add(&mut comparison, index)?;
        }
    }
    let check = if comparison.different == 0 {
        Check::Passed
    } else {
        Check::Failed
    };
    Ok((check, comparison))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cd::burn::audio::layout::{plan_layout, PlannedTrack};
    use crate::cd::cd_text_encode::{encode_cd_text, CdTextTrack};
    use crate::cd::types::{CdTrack, CdTrackTitle};

    fn layout() -> DiscLayout {
        let track = |seconds: u64| PlannedTrack {
            frames: seconds * 44_100 + 100,
            isrc: None,
        };
        plan_layout(&[vec![track(10), track(20)], vec![track(5)]]).unwrap()
    }

    fn disc(sectors: &[u32]) -> CdDisc {
        let track = |(sectors, number): (&u32, u32)| CdTrack {
            number,
            title: String::new(),
            artist: None,
            duration_seconds: Some(f64::from(*sectors) / 75.0),
        };
        CdDisc {
            drive_id: "disk6".to_string(),
            state: CdDiscState::Audio,
            free_sectors: None,
            rewritable: false,
            write_capabilities: None,
            disc_id: None,
            album: None,
            artist: None,
            tracks: sectors.iter().zip(1..).map(track).collect(),
        }
    }

    #[test]
    fn a_gapless_disc_must_have_the_tracks_that_were_sent() {
        let expected = expected_tracks(&layout(), BurnMode::Gapless);
        // The second track includes the gap before the third.
        assert_eq!(
            check_track_list(&disc(&[750, 1650, 376]), &expected),
            Check::Passed
        );
        // As macOS states them for a disc whose table of contents is exactly the above.
        assert_eq!(
            check_track_list(&disc(&[748, 1498, 374]), &expected),
            Check::Passed
        );
        for wrong in [
            &[750, 1650][..],
            &[750, 1651, 376],
            &[750, 1497, 376],
            &[750, 1650, 300],
        ] {
            assert_eq!(check_track_list(&disc(wrong), &expected), Check::Failed);
        }
        let mut blank = disc(&[]);
        blank.state = CdDiscState::Blank;
        assert_eq!(check_track_list(&blank, &expected), Check::Failed);
    }

    #[test]
    fn a_track_at_once_disc_may_have_the_drives_gaps() {
        let expected = expected_tracks(&layout(), BurnMode::TrackAtOnce);
        for (extra, check) in [
            (0, Check::Passed),
            (152, Check::Passed),
            (300, Check::Failed),
        ] {
            let sectors: Vec<u32> = expected.iter().map(|t| t.sectors.start() + extra).collect();
            assert_eq!(check_track_list(&disc(&sectors), &expected), check);
        }
    }

    fn album() -> CdTextAlbum {
        let track = |title: &str| CdTextTrack {
            title: title.to_string(),
            performer: "Somebody".to_string(),
            ..Default::default()
        };
        CdTextAlbum {
            title: "Caf\u{e9}".to_string(),
            performer: "Bj\u{f6}rk".to_string(),
            tracks: vec![
                track("One"),
                track("\u{141}\u{f3}d\u{17a}"),
                track("\u{65e5}\u{672c}"),
            ],
            ..Default::default()
        }
    }

    fn read_back(titles: &[&str]) -> CdDiscCdText {
        CdDiscCdText {
            drive_id: "disk6".to_string(),
            album: Some("Caf\u{e9}".to_string()),
            artist: Some("Bj\u{f6}rk ".to_string()),
            track_titles: titles
                .iter()
                .zip(1..)
                .map(|(title, number)| CdTrackTitle {
                    number,
                    title: title.to_string(),
                })
                .collect(),
            track_artists: Vec::new(),
        }
    }

    #[test]
    fn text_changed_on_purpose_is_expected() {
        let album = album();
        let changes = encode_cd_text(&album).unwrap().changes;
        let check = |titles: &[&str]| check_cd_text(Some(&read_back(titles)), &album, &changes);
        assert_eq!(check(&["One", "L\u{f3}dz"]), Check::Passed);
        assert_eq!(check(&["One", "\u{141}\u{f3}d\u{17a}"]), Check::Failed);
        assert_eq!(check(&["One"]), Check::Failed);
        assert_eq!(check_cd_text(None, &album, &changes), Check::Unreadable);
        assert_eq!(
            check_cd_text(None, &CdTextAlbum::default(), &[]),
            Check::Skipped
        );
    }

    #[test]
    fn silent_tracks_are_compared_after_the_others() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("sent.pcm");
        let quiet = 20_000usize;
        let loud: Vec<i16> = (0..60_000u32)
            .map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as i16)
            .collect();
        let samples = [vec![0i16; quiet * 2], loud.clone()].concat();
        let bytes: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
        std::fs::write(&path, bytes).unwrap();
        let track = |start_frame, frames| ExpectedTrack {
            sectors: 0..=0,
            start_frame,
            frames,
            unbroken: 0..50_000,
        };
        let expected = [track(0, 20_000), track(20_000, 30_000)];
        let run = |silence: i16, keep: bool| {
            let mut read = |number| {
                Ok(match number {
                    1 => vec![silence; quiet * 2],
                    // With the drive's own silence after it.
                    _ => [loud.clone(), vec![1; 400]].concat(),
                })
            };
            check_audio(&path, &expected, &mut read, &mut |_| keep).unwrap()
        };
        assert_eq!(run(0, true).0, Check::Passed);
        assert_eq!(run(0, true).1.compared, 50_000);
        assert_eq!(run(1, true).0, Check::Failed);
        assert_eq!(run(0, false).0, Check::Skipped);
    }

    #[test]
    fn stopping_early_keeps_a_difference_that_was_found() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("sent.pcm");
        let frames = 30_000usize;
        let sent: Vec<i16> = (0..frames as u32 * 4)
            .map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as i16)
            .collect();
        let bytes: Vec<u8> = sent.iter().flat_map(|s| s.to_le_bytes()).collect();
        std::fs::write(&path, bytes).unwrap();
        let expected = [0, frames as u64].map(|start_frame| ExpectedTrack {
            sectors: 0..=0,
            start_frame,
            frames: frames as u64,
            unbroken: 0..2 * frames as u64,
        });
        for (damage, result) in [(0, Check::Skipped), (1, Check::Failed)] {
            let mut read = |_| {
                let mut track = sent[..frames * 2].to_vec();
                track[frames] ^= damage;
                Ok(track)
            };
            // Stops before the second track.
            let mut keep_going = |done: f64| done == 0.0;
            let (check, _) = check_audio(&path, &expected, &mut read, &mut keep_going).unwrap();
            assert_eq!(check, result);
        }
    }
}
