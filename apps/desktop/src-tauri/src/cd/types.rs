use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CdDrive {
    pub id: String,
    pub name: String,
    pub has_disc: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CdTrack {
    pub number: u32,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub artist: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_seconds: Option<f64>,
}

/// What kind of disc is in the drive, as far as playing and burning are concerned.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CdDiscState {
    /// Has audio tracks to play or rip.
    #[default]
    Audio,
    /// Recordable and empty.
    Blank,
    /// Recordable but already holds content we can't burn to (an open session, or a
    /// rewritable disc that would need erasing).
    Written,
    /// Closed and not erasable: pressed media or a finalized CD-R without audio.
    NotWritable,
}

/// The write modes a drive offers for the blank disc in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CdWriteCapabilities {
    /// Needed for gapless groups.
    pub session_at_once: bool,
    pub cd_text: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CdDisc {
    pub drive_id: String,
    #[serde(default)]
    pub state: CdDiscState,
    /// Writable 2352-byte sectors (75 per second of audio). Only known for blank discs.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub free_sectors: Option<u32>,
    /// The disc is a CD-RW (or other erasable media). False when unknown.
    #[serde(default)]
    pub rewritable: bool,
    /// Only asked for blank discs, in builds that can burn.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub write_capabilities: Option<CdWriteCapabilities>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disc_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub album: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub artist: Option<String>,
    pub tracks: Vec<CdTrack>,
}

/// CD-Text metadata fetched after the fast status-XML track list.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CdDiscCdText {
    pub drive_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub album: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub artist: Option<String>,
    pub track_titles: Vec<CdTrackTitle>,
    pub track_artists: Vec<CdTrackArtist>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CdTrackTitle {
    pub number: u32,
    pub title: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CdTrackArtist {
    pub number: u32,
    pub artist: String,
}

/// What a disc's CD-Text says, however it was read. Tracks are keyed by number.
#[derive(Debug, Default, Clone)]
pub struct ParsedCdText {
    pub album: Option<String>,
    pub artist: Option<String>,
    pub track_titles: HashMap<u32, String>,
    pub track_artists: HashMap<u32, String>,
}

impl ParsedCdText {
    pub fn is_empty(&self) -> bool {
        self.album.is_none()
            && self.artist.is_none()
            && self.track_titles.is_empty()
            && self.track_artists.is_empty()
    }

    /// For the UI; None when the disc has no text.
    pub fn into_disc_text(self, drive_id: impl Into<String>) -> Option<CdDiscCdText> {
        if self.is_empty() {
            return None;
        }
        let sorted = |by_track: HashMap<u32, String>| {
            let mut texts: Vec<_> = by_track.into_iter().collect();
            texts.sort_unstable();
            texts.into_iter()
        };
        Some(CdDiscCdText {
            drive_id: drive_id.into(),
            album: self.album,
            artist: self.artist,
            track_titles: sorted(self.track_titles)
                .map(|(number, title)| CdTrackTitle { number, title })
                .collect(),
            track_artists: sorted(self.track_artists)
                .map(|(number, artist)| CdTrackArtist { number, artist })
                .collect(),
        })
    }
}
