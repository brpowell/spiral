//! Album keys, album order and album grouping.

use crate::artists::album_artist_key;
use crate::names::{tag_name, UNKNOWN};
use crate::GroupTrack;
use std::cmp::Ordering;
use std::collections::BTreeMap;

/// Joins the two parts of an album key. Names never hold control characters,
/// so the parts split back apart on it.
pub const ALBUM_KEY_SEPARATOR: char = '\u{0}';

/// The album title as a key part: the normalized album tag, or [`UNKNOWN`].
pub fn album_title_key<T: GroupTrack + ?Sized>(track: &T) -> String {
    tag_name(track.album()).unwrap_or_else(|| UNKNOWN.to_owned())
}

/// The album a track belongs to: its [`album_title_key`] and
/// [`album_artist_key`], joined by [`ALBUM_KEY_SEPARATOR`].
pub fn album_key<T: GroupTrack + ?Sized>(track: &T) -> String {
    join_key(&album_title_key(track), &album_artist_key(track))
}

fn join_key(title: &str, artist: &str) -> String {
    let mut key = String::with_capacity(title.len() + artist.len() + 1);
    key.push_str(title);
    key.push(ALBUM_KEY_SEPARATOR);
    key.push_str(artist);
    key
}

/// Album order: disc (missing is disc 1), then track number (missing last),
/// then title by code point. Locale collation of titles is left to each
/// platform: see the crate docs.
pub fn compare_album_order<T: GroupTrack + ?Sized>(a: &T, b: &T) -> Ordering {
    let disc = |t: &T| t.disc_number().unwrap_or(1);
    // `None` after every number.
    let number = |t: &T| (t.track_number().is_none(), t.track_number());
    disc(a)
        .cmp(&disc(b))
        .then_with(|| number(a).cmp(&number(b)))
        .then_with(|| a.title().cmp(b.title()))
}

/// One album: tracks sharing an [`album_key`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Album {
    /// The [`album_key`] of every track in it.
    pub key: String,
    /// The album title, or [`UNKNOWN`].
    pub title: String,
    /// The album artist to show, or [`UNKNOWN`]. It is also the album's
    /// discography artist key ([`album_artist_key`]).
    pub artist: String,
    /// The first year in album order.
    pub year: Option<i64>,
    /// Indexes into the grouped slice, in album order
    /// ([`compare_album_order`]).
    pub tracks: Vec<usize>,
}

/// Groups tracks into albums, sorted by key. Each album's tracks are indexes
/// into `tracks`.
pub fn group_albums<T: GroupTrack>(tracks: &[T]) -> Vec<Album> {
    let mut groups: BTreeMap<(String, String), Vec<usize>> = BTreeMap::new();
    for (index, track) in tracks.iter().enumerate() {
        groups
            .entry((album_title_key(track), album_artist_key(track)))
            .or_default()
            .push(index);
    }
    groups
        .into_iter()
        .map(|((title, artist), mut members)| {
            // Stable, so tracks equal in album order keep the input order.
            members.sort_by(|&a, &b| compare_album_order(&tracks[a], &tracks[b]));
            let year = members.iter().find_map(|&i| tracks[i].year());
            Album {
                key: join_key(&title, &artist),
                title,
                artist,
                year,
                tracks: members,
            }
        })
        .collect()
}
