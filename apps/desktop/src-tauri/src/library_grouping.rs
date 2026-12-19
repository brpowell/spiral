//! Albums and artists for the UI, computed on read with `spiral-grouping`.
//!
//! Nothing here is stored: every call loads the tags grouping reads and the
//! tracks' art links, and runs the crate. The payload is lean: each track id
//! is sent once ([`LibraryGrouping::track_ids`]) and every group refers to
//! tracks by their index in that list. The UI joins the indexes with the
//! tracks it already holds.
//!
//! Key parts that are [`spiral_grouping::UNKNOWN`] are sent as keys (they are
//! identities: navigation state, `artist_artwork` owners) but as `None` in the
//! display fields, so the UI shows its own translated text for them.

use crate::ids::TrackId;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use spiral_grouping::{
    album_artist_key, album_key, album_title_key, group_albums, group_artists, is_unknown,
    performer_keys, pick_album_front, ArtRef, ArtistMode, GroupTrack, RULES_VERSION,
};
use std::collections::HashMap;

/// The tags grouping reads, for one library track.
#[derive(Debug, Clone)]
pub struct GroupingTrack {
    pub id: TrackId,
    pub title: String,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub album_artist: Option<String>,
    pub disc_number: Option<i64>,
    pub track_number: Option<i64>,
    pub year: Option<i64>,
}

impl GroupTrack for GroupingTrack {
    fn title(&self) -> &str {
        &self.title
    }
    fn artist(&self) -> Option<&str> {
        self.artist.as_deref()
    }
    fn album(&self) -> Option<&str> {
        self.album.as_deref()
    }
    fn album_artist(&self) -> Option<&str> {
        self.album_artist.as_deref()
    }
    fn disc_number(&self) -> Option<i64> {
        self.disc_number
    }
    fn track_number(&self) -> Option<i64> {
        self.track_number
    }
    fn year(&self) -> Option<i64> {
        self.year
    }
}

/// Every library track's grouping tags, in the library's order (the order
/// `db::get_all_tracks` uses, so artists list their tracks the way the
/// library does).
pub fn load_tracks(conn: &Connection) -> rusqlite::Result<Vec<GroupingTrack>> {
    let mut stmt = conn.prepare(
        "SELECT id, title, artist, album, album_artist, disc_number, track_number, year
         FROM tracks
         ORDER BY artist COLLATE NOCASE, album COLLATE NOCASE, track_number",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok(GroupingTrack {
            id: row.get(0)?,
            title: row.get(1)?,
            artist: row.get(2)?,
            album: row.get(3)?,
            album_artist: row.get(4)?,
            disc_number: row.get(5)?,
            track_number: row.get(6)?,
            year: row.get(7)?,
        })
    })?;
    rows.collect()
}

/// One track art link, owned (`track_artwork` row without its track).
struct Link {
    kind: String,
    hash: String,
}

/// Every track's art links, by track id.
fn load_art_links(conn: &Connection) -> rusqlite::Result<HashMap<TrackId, Vec<Link>>> {
    let mut stmt = conn.prepare("SELECT track_id, kind, artwork_hash FROM track_artwork")?;
    let mut links: HashMap<TrackId, Vec<Link>> = HashMap::new();
    let rows = stmt.query_map([], |row| {
        Ok((
            row.get::<_, TrackId>(0)?,
            Link {
                kind: row.get(1)?,
                hash: row.get(2)?,
            },
        ))
    })?;
    for row in rows {
        let (track, link) = row?;
        links.entry(track).or_default().push(link);
    }
    Ok(links)
}

/// The library's albums and artists. See the module docs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LibraryGrouping {
    /// `spiral_grouping::RULES_VERSION` the keys were made with.
    pub rules_version: u32,
    /// The index space every other field refers to.
    pub track_ids: Vec<TrackId>,
    /// Sorted by key.
    pub albums: Vec<AlbumGroup>,
    /// Artists in discography mode, sorted by key.
    pub discography: Vec<ArtistGroup>,
    /// Artists in performers mode, sorted by key.
    pub performers: Vec<ArtistGroup>,
    /// Per track: the index of its album in `albums`.
    pub track_albums: Vec<u32>,
    /// Per track: indexes into `performers`, in the order the track credits
    /// them.
    pub track_performers: Vec<Vec<u32>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AlbumGroup {
    pub key: String,
    /// The album title, `None` when unknown.
    pub title: Option<String>,
    /// The album artist to show, `None` when unknown.
    pub artist: Option<String>,
    /// The album's discography artist key (unknown included).
    pub artist_key: String,
    pub year: Option<i64>,
    /// The first track, in album order, linking the album's front pick.
    pub art_track: Option<u32>,
    /// Tracks in album order.
    pub tracks: Vec<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtistGroup {
    pub key: String,
    /// The name to show, `None` when unknown.
    pub name: Option<String>,
    /// Tracks in library order.
    pub tracks: Vec<u32>,
}

fn known(part: &str) -> Option<String> {
    (!is_unknown(part)).then(|| part.to_owned())
}

fn index(i: usize) -> u32 {
    u32::try_from(i).expect("more tracks than fit in u32")
}

fn artist_groups(tracks: &[GroupingTrack], mode: ArtistMode) -> Vec<ArtistGroup> {
    group_artists(tracks, mode)
        .into_iter()
        .map(|artist| ArtistGroup {
            name: known(&artist.key),
            tracks: artist.tracks.into_iter().map(index).collect(),
            key: artist.key,
        })
        .collect()
}

/// What grouping reads from the database: [`load`] it with the database
/// locked, then [`group`] it without.
pub struct Loaded {
    tracks: Vec<GroupingTrack>,
    links: HashMap<TrackId, Vec<Link>>,
}

pub fn load(conn: &Connection) -> rusqlite::Result<Loaded> {
    Ok(Loaded {
        tracks: load_tracks(conn)?,
        links: load_art_links(conn)?,
    })
}

/// Group the library at `conn`.
#[cfg(test)]
pub fn library_grouping(conn: &Connection) -> rusqlite::Result<LibraryGrouping> {
    load(conn).map(|loaded| group(&loaded))
}

pub fn group(loaded: &Loaded) -> LibraryGrouping {
    let Loaded { tracks, links } = loaded;
    let no_links: Vec<Link> = Vec::new();
    let links_of = |i: usize| links.get(&tracks[i].id).unwrap_or(&no_links);

    let mut track_albums = vec![0u32; tracks.len()];
    let albums = group_albums(tracks)
        .into_iter()
        .enumerate()
        .map(|(album_index, album)| {
            for &i in &album.tracks {
                track_albums[i] = index(album_index);
            }
            let front = pick_album_front(album.tracks.iter().map(|&i| {
                links_of(i).iter().map(|link| ArtRef {
                    kind: &link.kind,
                    artwork: &link.hash,
                })
            }));
            let art_track = front.and_then(|hash| {
                album
                    .tracks
                    .iter()
                    .copied()
                    .find(|&i| links_of(i).iter().any(|link| link.hash == hash))
            });
            AlbumGroup {
                title: known(&album.title),
                artist: known(&album.artist),
                artist_key: album.artist,
                year: album.year,
                art_track: art_track.map(index),
                tracks: album.tracks.into_iter().map(index).collect(),
                key: album.key,
            }
        })
        .collect();

    let discography = artist_groups(tracks, ArtistMode::Discography);
    let performers = artist_groups(tracks, ArtistMode::Performers);
    let performer_index: HashMap<&str, u32> = performers
        .iter()
        .enumerate()
        .map(|(i, artist)| (artist.key.as_str(), index(i)))
        .collect();
    let track_performers = tracks
        .iter()
        .map(|track| {
            performer_keys(track)
                .iter()
                .map(|key| performer_index[key.as_str()])
                .collect()
        })
        .collect();

    LibraryGrouping {
        rules_version: RULES_VERSION,
        track_ids: tracks.iter().map(|track| track.id.clone()).collect(),
        albums,
        discography,
        performers,
        track_albums,
        track_performers,
    }
}

/// Tags that are not (yet) a library track: a CD about to be imported, an
/// edit about to be saved.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TagFields {
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub artist: Option<String>,
    #[serde(default)]
    pub album: Option<String>,
    #[serde(default)]
    pub album_artist: Option<String>,
}

impl GroupTrack for TagFields {
    fn title(&self) -> &str {
        self.title.as_deref().unwrap_or("")
    }
    fn artist(&self) -> Option<&str> {
        self.artist.as_deref()
    }
    fn album(&self) -> Option<&str> {
        self.album.as_deref()
    }
    fn album_artist(&self) -> Option<&str> {
        self.album_artist.as_deref()
    }
    fn disc_number(&self) -> Option<i64> {
        None
    }
    fn track_number(&self) -> Option<i64> {
        None
    }
    fn year(&self) -> Option<i64> {
        None
    }
}

/// The grouping keys of one set of tags.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TagKeys {
    pub album_key: String,
    /// The album title, `None` when unknown.
    pub album_title: Option<String>,
    /// The discography artist key (unknown included).
    pub album_artist_key: String,
    /// The album artist to show, `None` when unknown.
    pub album_artist: Option<String>,
    /// Performers, in credit order. Never empty.
    pub performers: Vec<PerformerKey>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PerformerKey {
    pub key: String,
    /// The name to show, `None` when unknown.
    pub name: Option<String>,
}

pub fn tag_keys(tags: &TagFields) -> TagKeys {
    let title = album_title_key(tags);
    let artist = album_artist_key(tags);
    TagKeys {
        album_key: album_key(tags),
        album_title: known(&title),
        album_artist: known(&artist),
        album_artist_key: artist,
        performers: performer_keys(tags)
            .into_iter()
            .map(|key| PerformerKey {
                name: known(&key),
                key,
            })
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use spiral_grouping::UNKNOWN;

    fn conn() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        crate::db_migrations::run(&conn, None).unwrap();
        conn.execute(
            "INSERT INTO sources (name, root_path, created_at) VALUES ('Music', '/music', 'now')",
            [],
        )
        .unwrap();
        conn
    }

    struct Row<'a> {
        title: &'a str,
        artist: Option<&'a str>,
        album: Option<&'a str>,
        album_artist: Option<&'a str>,
        track_number: Option<i64>,
        year: Option<i64>,
        front: Option<&'a str>,
    }

    const ROW: Row<'static> = Row {
        title: "",
        artist: None,
        album: None,
        album_artist: None,
        track_number: None,
        year: None,
        front: None,
    };

    fn insert(conn: &Connection, row: Row<'_>) -> TrackId {
        let id = TrackId::new();
        conn.execute(
            "INSERT INTO tracks (id, title, artist, album, album_artist, track_number, year,
                                 source_id, rel_path, date_added)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 1, ?1, 'now')",
            rusqlite::params![
                id,
                row.title,
                row.artist,
                row.album,
                row.album_artist,
                row.track_number,
                row.year
            ],
        )
        .unwrap();
        if let Some(hash) = row.front {
            conn.execute(
                "INSERT OR IGNORE INTO artwork (hash, mime, byte_size) VALUES (?1, 'image/jpeg', 1)",
                [hash],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO track_artwork (track_id, kind, artwork_hash) VALUES (?1, 'front', ?2)",
                rusqlite::params![id, hash],
            )
            .unwrap();
        }
        id
    }

    fn ids(grouping: &LibraryGrouping, indexes: &[u32]) -> Vec<TrackId> {
        indexes
            .iter()
            .map(|&i| grouping.track_ids[i as usize].clone())
            .collect()
    }

    #[test]
    fn groups_albums_with_year_and_front_pick() {
        let conn = conn();
        let one = insert(
            &conn,
            Row {
                title: "One",
                artist: Some("Café Tacvba"),
                album: Some("Re"),
                track_number: Some(1),
                year: Some(1994),
                front: Some("override"),
                ..ROW
            },
        );
        let two = insert(
            &conn,
            Row {
                title: "Two",
                // NFD and a doubled space: the same album after normalizing.
                artist: Some("Cafe\u{301}  Tacvba"),
                album: Some(" Re"),
                track_number: Some(2),
                year: Some(1999),
                front: Some("shared"),
                ..ROW
            },
        );
        let three = insert(
            &conn,
            Row {
                title: "Three",
                artist: Some("Café Tacvba"),
                album: Some("Re"),
                track_number: Some(3),
                front: Some("shared"),
                ..ROW
            },
        );

        let grouping = library_grouping(&conn).unwrap();
        assert_eq!(grouping.rules_version, RULES_VERSION);
        assert_eq!(grouping.albums.len(), 1);
        let album = &grouping.albums[0];
        assert_eq!(album.key, "Re\u{0}Café Tacvba");
        assert_eq!(album.title.as_deref(), Some("Re"));
        assert_eq!(album.artist.as_deref(), Some("Café Tacvba"));
        assert_eq!(album.artist_key, "Café Tacvba");
        assert_eq!(album.year, Some(1994));
        assert_eq!(ids(&grouping, &album.tracks), [one, two.clone(), three]);
        // The front most tracks link, shown from the first track linking it.
        let art_track = album.art_track.unwrap();
        assert_eq!(grouping.track_ids[art_track as usize], two);
        assert!(grouping.track_albums.iter().all(|&a| a == 0));
    }

    #[test]
    fn unknown_parts_are_keys_but_not_names() {
        let conn = conn();
        let untagged = insert(
            &conn,
            Row {
                title: "Untagged",
                ..ROW
            },
        );
        let grouping = library_grouping(&conn).unwrap();
        let album = &grouping.albums[0];
        assert_eq!(album.key, format!("{UNKNOWN}\u{0}{UNKNOWN}"));
        assert_eq!(
            (album.title.as_deref(), album.artist.as_deref()),
            (None, None)
        );
        assert_eq!(album.artist_key, UNKNOWN);
        assert_eq!(album.art_track, None);
        for artists in [&grouping.discography, &grouping.performers] {
            assert_eq!(artists.len(), 1);
            assert_eq!(artists[0].key, UNKNOWN);
            assert_eq!(artists[0].name, None);
            assert_eq!(
                ids(&grouping, &artists[0].tracks),
                std::slice::from_ref(&untagged)
            );
        }
    }

    #[test]
    fn performers_keep_credit_order_per_track() {
        let conn = conn();
        insert(
            &conn,
            Row {
                title: "Duet",
                artist: Some("Zed; Amy ;Zed"),
                album: Some("Duets"),
                ..ROW
            },
        );
        insert(
            &conn,
            Row {
                title: "Hit",
                artist: Some("Amy"),
                album: Some("Hits"),
                album_artist: Some("Various Artists"),
                ..ROW
            },
        );
        let grouping = library_grouping(&conn).unwrap();
        let keys = |artists: &[ArtistGroup]| {
            artists
                .iter()
                .map(|a| a.key.clone())
                .collect::<Vec<String>>()
        };
        assert_eq!(keys(&grouping.performers), ["Amy", "Zed"]);
        assert_eq!(
            keys(&grouping.discography),
            ["Various Artists", "Zed; Amy ;Zed"]
        );
        let duet = (0..grouping.track_ids.len())
            .find(|&i| {
                grouping.albums[grouping.track_albums[i] as usize]
                    .key
                    .starts_with("Duets")
            })
            .unwrap();
        let named: Vec<&str> = grouping.track_performers[duet]
            .iter()
            .map(|&i| grouping.performers[i as usize].key.as_str())
            .collect();
        assert_eq!(named, ["Zed", "Amy"]);
        let amy = &grouping.performers[0];
        assert_eq!(amy.tracks.len(), 2);
    }

    #[test]
    fn empty_library() {
        let grouping = library_grouping(&conn()).unwrap();
        assert!(grouping.track_ids.is_empty());
        assert!(grouping.albums.is_empty());
        assert!(grouping.performers.is_empty());
    }

    #[test]
    fn payload_is_camel_case_with_null_for_unknown() {
        let conn = conn();
        insert(&conn, Row { title: "x", ..ROW });
        let json = serde_json::to_value(library_grouping(&conn).unwrap()).unwrap();
        let album = &json["albums"][0];
        assert!(album["title"].is_null());
        assert!(album["artTrack"].is_null());
        assert_eq!(album["artistKey"], UNKNOWN);
        assert!(json["trackPerformers"].is_array());
        assert!(json["rulesVersion"].is_number());
    }

    #[test]
    fn tag_keys_match_the_crate() {
        let keys = tag_keys(&TagFields {
            album: Some("  Homogenic ".into()),
            artist: Some("Björk; Mark  Bell".into()),
            ..TagFields::default()
        });
        assert_eq!(keys.album_key, "Homogenic\u{0}Björk; Mark Bell");
        assert_eq!(keys.album_title.as_deref(), Some("Homogenic"));
        assert_eq!(keys.album_artist_key, "Björk; Mark Bell");
        let performers: Vec<(&str, Option<&str>)> = keys
            .performers
            .iter()
            .map(|p| (p.key.as_str(), p.name.as_deref()))
            .collect();
        assert_eq!(
            performers,
            [("Björk", Some("Björk")), ("Mark Bell", Some("Mark Bell"))]
        );

        let blank = tag_keys(&TagFields::default());
        assert_eq!(blank.album_title, None);
        assert_eq!(blank.album_artist, None);
        assert_eq!(blank.album_artist_key, UNKNOWN);
        assert_eq!(
            blank.performers,
            [PerformerKey {
                key: UNKNOWN.to_owned(),
                name: None
            }]
        );
    }

    /// Times the command's two halves on a library copy (never the live one):
    /// `SPIRAL_GROUPING_BENCH_DB=/path/to/copy/Library.db cargo test --release
    /// --lib library_grouping::tests::bench -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn bench() {
        use std::time::Instant;
        let path = std::env::var("SPIRAL_GROUPING_BENCH_DB").expect("SPIRAL_GROUPING_BENCH_DB");
        let conn =
            Connection::open_with_flags(&path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        for _ in 0..3 {
            let start = Instant::now();
            let loaded = load(&conn).unwrap();
            let loaded_at = start.elapsed();
            let grouping = group(&loaded);
            let grouped_at = start.elapsed();
            let json = serde_json::to_vec(&grouping).unwrap();
            let total = start.elapsed();
            println!(
                "{} tracks, {} albums, {} artists: load {:?}, group {:?}, json {:?} ({} KiB)",
                grouping.track_ids.len(),
                grouping.albums.len(),
                grouping.performers.len(),
                loaded_at,
                grouped_at - loaded_at,
                total - grouped_at,
                json.len() / 1024,
            );
        }
    }
}
