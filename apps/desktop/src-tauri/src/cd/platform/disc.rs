//! Shared helpers for building `CdDisc` from a TOC track list.

use std::collections::HashMap;

use super::disc_state::{BlankDisc, DiscContents};
use crate::cd::disc_id;
use crate::cd::types::{CdDisc, CdDiscState, CdTrack};

/// Build the `CdDisc` a platform read found, before CD-Text arrives.
pub fn build_disc(drive_id: &str, contents: &DiscContents) -> CdDisc {
    match contents {
        DiscContents::Audio(toc_tracks) => {
            build_disc_from_tracks(drive_id, toc_tracks, None, None, &HashMap::new())
        }
        DiscContents::Blank(blank) => build_blank_disc(drive_id, blank),
    }
}

/// A blank disc has no tracks and no disc id, so nothing looks it up.
fn build_blank_disc(drive_id: &str, blank: &BlankDisc) -> CdDisc {
    CdDisc {
        drive_id: drive_id.to_string(),
        state: CdDiscState::Blank,
        free_sectors: blank.free_sectors,
        rewritable: blank.rewritable,
        write_capabilities: None,
        disc_id: None,
        album: None,
        artist: None,
        tracks: Vec::new(),
    }
}

/// Build a `CdDisc` from TOC durations and optional CD-Text titles.
fn build_disc_from_tracks(
    drive_id: &str,
    toc_tracks: &[(u32, f64)],
    album: Option<String>,
    artist: Option<String>,
    cdtext_titles: &HashMap<u32, String>,
) -> CdDisc {
    let mut tracks = Vec::new();
    for (number, duration_seconds) in toc_tracks {
        let title = cdtext_titles
            .get(number)
            .cloned()
            .unwrap_or_else(|| format!("Track {number}"));
        tracks.push(CdTrack {
            number: *number,
            title,
            artist: artist.clone(),
            duration_seconds: Some(*duration_seconds),
        });
    }
    tracks.sort_by_key(|track| track.number);
    let disc_id = if toc_tracks.is_empty() {
        None
    } else {
        Some(disc_id::compute_disc_id(toc_tracks))
    };
    CdDisc {
        drive_id: drive_id.to_string(),
        state: CdDiscState::Audio,
        free_sectors: None,
        rewritable: false,
        write_capabilities: None,
        disc_id,
        album,
        artist,
        tracks,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audio_disc_keeps_tracks_and_disc_id() {
        let disc = build_disc("disk4", &DiscContents::Audio(vec![(2, 200.0), (1, 180.0)]));
        assert_eq!(disc.state, CdDiscState::Audio);
        assert!(disc.disc_id.is_some());
        let numbers: Vec<u32> = disc.tracks.iter().map(|t| t.number).collect();
        assert_eq!(numbers, vec![1, 2]);
        assert_eq!(disc.tracks[0].title, "Track 1");
    }

    #[test]
    fn blank_disc_has_no_tracks_or_disc_id() {
        let disc = build_disc(
            "disk4",
            &DiscContents::Blank(BlankDisc {
                free_sectors: Some(359_849),
                rewritable: true,
            }),
        );
        assert_eq!(disc.state, CdDiscState::Blank);
        assert!(disc.tracks.is_empty());
        assert_eq!(disc.disc_id, None);
        assert_eq!(disc.free_sectors, Some(359_849));
        assert!(disc.rewritable);

        let json = serde_json::to_value(&disc).unwrap();
        assert_eq!(json["state"], "blank");
        assert_eq!(json["freeSectors"], 359_849);
        assert!(json.get("discId").is_none());
    }
}
