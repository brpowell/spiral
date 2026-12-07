//! Artist keys and artist grouping.

use crate::names::{split_artist_field, tag_name, UNKNOWN};
use crate::GroupTrack;
use std::collections::BTreeMap;

/// Which artists a track counts towards.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ArtistMode {
    /// One artist per track: its [`album_artist_key`].
    Discography,
    /// Every artist the track credits: its [`performer_keys`].
    Performers,
}

/// The discography artist: the normalized album artist, else the normalized
/// artist, else [`UNKNOWN`]. Not split on `;`. It is the second part of the
/// track's album key.
pub fn album_artist_key<T: GroupTrack + ?Sized>(track: &T) -> String {
    tag_name(track.album_artist())
        .or_else(|| tag_name(track.artist()))
        .unwrap_or_else(|| UNKNOWN.to_owned())
}

/// The performers: the artist field split on `;` with duplicates removed
/// (first one kept), or the [`album_artist_key`] when that leaves no names.
/// Never empty.
pub fn performer_keys<T: GroupTrack + ?Sized>(track: &T) -> Vec<String> {
    let mut keys: Vec<String> = Vec::new();
    for name in split_artist_field(track.artist()) {
        if !keys.contains(&name) {
            keys.push(name);
        }
    }
    if keys.is_empty() {
        keys.push(album_artist_key(track));
    }
    keys
}

/// One artist: the tracks whose keys in a mode include this key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Artist {
    /// The artist key, which is also the name to show, or [`UNKNOWN`].
    pub key: String,
    /// Indexes into the grouped slice, in input order. Sort them for display.
    pub tracks: Vec<usize>,
}

/// Groups tracks into artists for `mode`, sorted by key. In performers mode
/// a track is in every artist it credits.
pub fn group_artists<T: GroupTrack>(tracks: &[T], mode: ArtistMode) -> Vec<Artist> {
    let mut groups: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for (index, track) in tracks.iter().enumerate() {
        let keys = match mode {
            ArtistMode::Discography => vec![album_artist_key(track)],
            ArtistMode::Performers => performer_keys(track),
        };
        for key in keys {
            groups.entry(key).or_default().push(index);
        }
    }
    groups
        .into_iter()
        .map(|(key, tracks)| Artist { key, tracks })
        .collect()
}
