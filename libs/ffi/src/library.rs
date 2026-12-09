//! Reads for the UI: tracks, playlists, albums and artists from the replica.
//!
//! Albums and artists are grouped on every read by `spiral-grouping`. Groups
//! carry keys, display fields and track ids, not repeated tracks: join the
//! ids with [`Replica::tracks`].
//!
//! Key parts that are the unknown placeholder stay in keys (they are
//! identities) and are `None` in display fields, so the UI shows its own
//! translated text. Lists come back in a stable code-point order; sort them
//! with the platform's localized comparison for display.

use crate::{Replica, SpiralError};
use spiral_grouping::{
    album_artist_key, album_key, album_title_key, compare_album_order, group_albums, group_artists,
    is_unknown, performer_keys, pick_album_front, ArtRef, GroupTrack, FRONT_KIND,
};
use spiral_sync::{ArtLink, Track};
use std::cmp::Ordering;
use std::collections::{BTreeSet, HashMap};

/// Which artists a track counts towards.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ArtistMode {
    /// One artist per track: its album artist (else its artist).
    Discography,
    /// Every artist the track credits.
    Performers,
}

impl From<ArtistMode> for spiral_grouping::ArtistMode {
    fn from(m: ArtistMode) -> Self {
        match m {
            ArtistMode::Discography => spiral_grouping::ArtistMode::Discography,
            ArtistMode::Performers => spiral_grouping::ArtistMode::Performers,
        }
    }
}

/// One track, with the grouping keys it belongs to.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct TrackInfo {
    pub id: String,
    pub title: String,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub album_artist: Option<String>,
    pub track_number: Option<i64>,
    pub total_tracks: Option<i64>,
    pub disc_number: Option<i64>,
    pub total_discs: Option<i64>,
    pub year: Option<i64>,
    pub genre: Option<String>,
    pub duration_seconds: Option<f64>,
    pub sample_rate: Option<i64>,
    pub bitrate: Option<i64>,
    pub codec: Option<String>,
    /// RFC 3339.
    pub date_added: String,
    /// The album it is in ([`AlbumInfo::key`]).
    pub album_key: String,
    /// Its discography artist ([`ArtistMode::Discography`] key).
    pub album_artist_key: String,
    /// The artists it credits ([`ArtistMode::Performers`] keys), in credit
    /// order. Never empty.
    pub performer_keys: Vec<String>,
    /// The hash of its own front image, if it has one.
    pub front_artwork: Option<String>,
    /// Its audio file's version: opaque, compared only for equality. It
    /// changes when the file changes outside Spiral.
    pub audio_version: String,
}

/// One playlist and its tracks.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PlaylistInfo {
    pub id: String,
    pub title: String,
    pub description: Option<String>,
    /// RFC 3339.
    pub date_created: String,
    /// Fractional position key for the sidebar order.
    pub position: String,
    pub image_mode: String,
    pub cover_background: Option<String>,
    pub cover_background_end: Option<String>,
    pub cover_icon: Option<String>,
    /// The hash of the playlist's own image (its "cover" art link), shown
    /// when `image_mode` is `custom`.
    pub cover: Option<String>,
    /// In playlist order.
    pub track_ids: Vec<String>,
}

/// One album: tracks sharing an album key.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AlbumInfo {
    pub key: String,
    /// The album title; `None` when unknown.
    pub title: Option<String>,
    /// The album artist to show; `None` when unknown.
    pub artist: Option<String>,
    /// The album's discography artist key (the unknown placeholder included).
    pub artist_key: String,
    /// The first year in album order.
    pub year: Option<i64>,
    /// The hash of the album's front image.
    pub front_artwork: Option<String>,
    /// In album order: disc, track number, then title by code point.
    pub track_ids: Vec<String>,
}

/// One artist: the tracks whose keys in a mode include it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ArtistInfo {
    pub key: String,
    /// The name to show; `None` when unknown.
    pub name: Option<String>,
    /// Album by album: by album title by code point (unknown first, as its
    /// placeholder sorts before any title), then album key (so same-titled
    /// albums stay apart), then album order (disc, track number, title).
    /// Re-sort the titles with the platform's localized comparison if needed.
    pub track_ids: Vec<String>,
    /// The albums those tracks are in, sorted by key.
    pub album_keys: Vec<String>,
    /// The hash of the artist's portrait, if one is set. Portraits belong to
    /// the artist key, so both modes show the same one.
    pub portrait: Option<String>,
}

/// A replica track as grouping reads it.
struct Tags<'a>(&'a Track);

impl GroupTrack for Tags<'_> {
    fn title(&self) -> &str {
        &self.0.title
    }
    fn artist(&self) -> Option<&str> {
        self.0.artist.as_deref()
    }
    fn album(&self) -> Option<&str> {
        self.0.album.as_deref()
    }
    fn album_artist(&self) -> Option<&str> {
        self.0.album_artist.as_deref()
    }
    fn disc_number(&self) -> Option<i64> {
        self.0.disc_number
    }
    fn track_number(&self) -> Option<i64> {
        self.0.track_number
    }
    fn year(&self) -> Option<i64> {
        self.0.year
    }
}

fn known(part: &str) -> Option<String> {
    (!is_unknown(part)).then(|| part.to_owned())
}

/// Track art links by track id.
fn links_by_track(links: &[ArtLink]) -> HashMap<&str, Vec<ArtRef<'_>>> {
    let mut by_track: HashMap<&str, Vec<ArtRef<'_>>> = HashMap::new();
    for link in links {
        by_track.entry(&link.owner).or_default().push(ArtRef {
            kind: &link.kind,
            artwork: &link.artwork.hash,
        });
    }
    by_track
}

fn albums(tracks: &[Track], links: &[ArtLink]) -> Vec<AlbumInfo> {
    let tags: Vec<Tags> = tracks.iter().map(Tags).collect();
    let links = links_by_track(links);
    group_albums(&tags)
        .into_iter()
        .map(|album| {
            let front = pick_album_front(album.tracks.iter().map(|&i| {
                links
                    .get(tracks[i].id.as_str())
                    .map(Vec::as_slice)
                    .unwrap_or_default()
                    .iter()
                    .copied()
            }));
            AlbumInfo {
                title: known(&album.title),
                artist: known(&album.artist),
                year: album.year,
                front_artwork: front.map(str::to_owned),
                track_ids: album.tracks.iter().map(|&i| tracks[i].id.clone()).collect(),
                artist_key: album.artist,
                key: album.key,
            }
        })
        .collect()
}

/// The art kind an artist's picture is stored under.
const PORTRAIT_KIND: &str = "portrait";
/// The art kind a playlist's own image is stored under.
const COVER_KIND: &str = "cover";

fn artists(tracks: &[Track], mode: ArtistMode, links: &[ArtLink]) -> Vec<ArtistInfo> {
    let portraits: HashMap<&str, &str> = links
        .iter()
        .filter(|l| l.kind == PORTRAIT_KIND)
        .map(|l| (l.owner.as_str(), l.artwork.hash.as_str()))
        .collect();
    let tags: Vec<Tags> = tracks.iter().map(Tags).collect();
    let album_keys: Vec<String> = tags.iter().map(album_key).collect();
    let album_titles: Vec<String> = tags.iter().map(album_title_key).collect();
    // As the desktop shows an artist: album by album, by title so albums of
    // other artists (performers mode) don't come first, then by key so
    // same-titled albums stay apart, then album order.
    let by_album = |&a: &usize, &b: &usize| -> Ordering {
        album_titles[a]
            .cmp(&album_titles[b])
            .then_with(|| album_keys[a].cmp(&album_keys[b]))
            .then_with(|| compare_album_order(&tags[a], &tags[b]))
            .then_with(|| tracks[a].id.cmp(&tracks[b].id))
    };
    group_artists(&tags, mode.into())
        .into_iter()
        .map(|artist| {
            let mut members = artist.tracks;
            members.sort_by(by_album);
            let albums: BTreeSet<&str> = members.iter().map(|&i| album_keys[i].as_str()).collect();
            ArtistInfo {
                portrait: portraits.get(artist.key.as_str()).map(|&h| h.to_owned()),
                name: known(&artist.key),
                key: artist.key,
                track_ids: members.iter().map(|&i| tracks[i].id.clone()).collect(),
                album_keys: albums.into_iter().map(str::to_owned).collect(),
            }
        })
        .collect()
}

fn track_info(track: Track, front: Option<&str>) -> TrackInfo {
    let tags = Tags(&track);
    let album_key = album_key(&tags);
    let album_artist_key = album_artist_key(&tags);
    let performer_keys = performer_keys(&tags);
    TrackInfo {
        album_key,
        album_artist_key,
        performer_keys,
        front_artwork: front.map(str::to_owned),
        id: track.id,
        title: track.title,
        artist: track.artist,
        album: track.album,
        album_artist: track.album_artist,
        track_number: track.track_number,
        total_tracks: track.total_tracks,
        disc_number: track.disc_number,
        total_discs: track.total_discs,
        year: track.year,
        genre: track.genre,
        duration_seconds: track.duration_seconds,
        sample_rate: track.sample_rate,
        bitrate: track.bitrate,
        codec: track.codec,
        date_added: track.date_added,
        audio_version: track.audio_version,
    }
}

#[uniffi::export]
impl Replica {
    /// Every track, by id.
    pub fn tracks(&self) -> Result<Vec<TrackInfo>, SpiralError> {
        let (tracks, links) = self.with(|r| Ok((r.read_tracks()?, r.read_track_artwork()?)))?;
        let fronts: HashMap<&str, &str> = links
            .iter()
            .filter(|l| l.kind == FRONT_KIND)
            .map(|l| (l.owner.as_str(), l.artwork.hash.as_str()))
            .collect();
        Ok(tracks
            .into_iter()
            .map(|t| {
                let front = fronts.get(t.id.as_str()).copied();
                track_info(t, front)
            })
            .collect())
    }

    /// Every playlist, by position then id, each with its tracks in order.
    pub fn playlists(&self) -> Result<Vec<PlaylistInfo>, SpiralError> {
        let (playlists, mut entries, links) = self.with(|r| {
            Ok((
                r.read_playlists()?,
                r.read_playlist_tracks()?,
                r.read_playlist_artwork()?,
            ))
        })?;
        let mut covers: HashMap<String, String> = links
            .into_iter()
            .filter(|l| l.kind == COVER_KIND)
            .map(|l| (l.owner, l.artwork.hash))
            .collect();
        entries.sort_by(|a, b| {
            (&a.playlist_id, &a.position, &a.track_id).cmp(&(
                &b.playlist_id,
                &b.position,
                &b.track_id,
            ))
        });
        let mut track_ids: HashMap<String, Vec<String>> = HashMap::new();
        for entry in entries {
            track_ids
                .entry(entry.playlist_id)
                .or_default()
                .push(entry.track_id);
        }
        let mut out: Vec<PlaylistInfo> = playlists
            .into_iter()
            .map(|p| PlaylistInfo {
                track_ids: track_ids.remove(&p.id).unwrap_or_default(),
                cover: covers.remove(&p.id),
                id: p.id,
                title: p.title,
                description: p.description,
                date_created: p.date_created,
                position: p.position,
                image_mode: p.image_mode,
                cover_background: p.cover_background,
                cover_background_end: p.cover_background_end,
                cover_icon: p.cover_icon,
            })
            .collect();
        out.sort_by(|a, b| (&a.position, &a.id).cmp(&(&b.position, &b.id)));
        Ok(out)
    }

    /// Every album, sorted by key.
    pub fn albums(&self) -> Result<Vec<AlbumInfo>, SpiralError> {
        let (tracks, links) = self.with(|r| Ok((r.read_tracks()?, r.read_track_artwork()?)))?;
        Ok(albums(&tracks, &links))
    }

    /// The track ids of one album, in album order; empty when no album has
    /// the key. Groups the whole catalog, as `albums()` does.
    pub fn album_track_ids(&self, album_key: String) -> Result<Vec<String>, SpiralError> {
        let tracks = self.with(|r| r.read_tracks())?;
        let tags: Vec<Tags> = tracks.iter().map(Tags).collect();
        Ok(group_albums(&tags)
            .into_iter()
            .find(|a| a.key == album_key)
            .map(|a| a.tracks.iter().map(|&i| tracks[i].id.clone()).collect())
            .unwrap_or_default())
    }

    /// The track ids of one playlist, in playlist order (a track listed
    /// twice is here twice); empty when there is no such playlist.
    pub fn playlist_track_ids(&self, playlist_id: String) -> Result<Vec<String>, SpiralError> {
        let mut entries: Vec<_> = self
            .with(|r| r.read_playlist_tracks())?
            .into_iter()
            .filter(|e| e.playlist_id == playlist_id)
            .collect();
        entries.sort_by(|a, b| (&a.position, &a.track_id).cmp(&(&b.position, &b.track_id)));
        Ok(entries.into_iter().map(|e| e.track_id).collect())
    }

    /// Every image the library shows, by hash, once each and sorted: track
    /// fronts (album covers are picked from these), artist portraits and
    /// playlist covers. For saving them ahead of time; it reads the art links
    /// only, no grouping.
    pub fn artwork_hashes(&self) -> Result<Vec<String>, SpiralError> {
        let (tracks, artists, playlists) = self.with(|r| {
            Ok((
                r.read_track_artwork()?,
                r.read_artist_artwork()?,
                r.read_playlist_artwork()?,
            ))
        })?;
        let fronts = tracks.into_iter().filter(|l| l.kind == FRONT_KIND);
        let portraits = artists.into_iter().filter(|l| l.kind == PORTRAIT_KIND);
        let covers = playlists.into_iter().filter(|l| l.kind == COVER_KIND);
        let hashes: BTreeSet<String> = fronts
            .chain(portraits)
            .chain(covers)
            .map(|l| l.artwork.hash)
            .collect();
        Ok(hashes.into_iter().collect())
    }

    /// Every artist in `mode`, sorted by key.
    pub fn artists(&self, mode: ArtistMode) -> Result<Vec<ArtistInfo>, SpiralError> {
        let (tracks, links) = self.with(|r| Ok((r.read_tracks()?, r.read_artist_artwork()?)))?;
        Ok(artists(&tracks, mode, &links))
    }
}
